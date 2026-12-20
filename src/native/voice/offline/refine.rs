// A second pass runs solely on the ASR worker. Never decode a truncated command.
use super::*;
use config::OfflineRecognizerConfig;
use std::process::{Command, Stdio};
use std::time::Duration;

struct Sense {
    recognizer: Handle,
    create: unsafe extern "C" fn(Handle) -> Handle,
    accept: unsafe extern "C" fn(Handle, i32, *const f32, i32),
    decode: unsafe extern "C" fn(Handle, Handle),
    json: Output,
    release: unsafe extern "C" fn(*const c_char),
    destroy: unsafe extern "C" fn(Handle),
    free: unsafe extern "C" fn(Handle),
}
impl Drop for Sense {
    fn drop(&mut self) {
        if !self.recognizer.is_null() {
            unsafe { (self.free)(self.recognizer) }
        }
    }
}
impl Sense {
    unsafe fn load() -> Option<Self> {
        let base = contents()?;
        let path = |s: &str| CString::new(base.join(s).as_os_str().as_encoded_bytes()).ok();
        let model = path("Resources/sense/model.int8.onnx")?;
        let tokens = path("Resources/sense/tokens.txt")?;
        if !base.join("Resources/sense/model.int8.onnx").is_file()
            || !base.join("Resources/sense/tokens.txt").is_file()
        {
            return None;
        }
        // Keep one library reference across microphone restarts.
        static LIB: OnceLock<usize> = OnceLock::new();
        let file = path("Frameworks/libsherpa-onnx-c-api.dylib")?;
        let lib = *LIB.get_or_init(|| dlopen(file.as_ptr(), 2 | 4 | 0x100) as usize) as Handle;
        if lib.is_null() {
            return None;
        }
        macro_rules! api {
            ($name:literal,$t:ty) => {{
                let p = dlsym(lib, $name.as_ptr());
                if p.is_null() {
                    return None;
                }
                std::mem::transmute::<Handle, $t>(p)
            }};
        }
        let version = api!(
            c"SherpaOnnxGetVersionStr",
            unsafe extern "C" fn() -> *const c_char
        );
        if CStr::from_ptr(version()).to_bytes() != b"2.0.1" {
            return None;
        }
        let new = api!(
            c"SherpaOnnxCreateOfflineRecognizer",
            unsafe extern "C" fn(*const OfflineRecognizerConfig) -> Handle
        );
        // C configuration consists exclusively of nullable pointers and numbers.
        let mut cfg: OfflineRecognizerConfig = std::mem::zeroed();
        cfg.feat_config.sample_rate = 16000;
        cfg.feat_config.feature_dim = 80;
        cfg.model_config.tokens = tokens.as_ptr();
        cfg.model_config.num_threads = 4;
        cfg.model_config.provider = c"cpu".as_ptr();
        cfg.model_config.sense_voice.model = model.as_ptr();
        cfg.model_config.sense_voice.use_itn = 1;
        cfg.decoding_method = c"greedy_search".as_ptr();
        let mut engine = Self {
            create: api!(
                c"SherpaOnnxCreateOfflineStream",
                unsafe extern "C" fn(Handle) -> Handle
            ),
            accept: api!(
                c"SherpaOnnxAcceptWaveformOffline",
                unsafe extern "C" fn(Handle, i32, *const f32, i32)
            ),
            decode: api!(
                c"SherpaOnnxDecodeOfflineStream",
                unsafe extern "C" fn(Handle, Handle)
            ),
            json: api!(c"SherpaOnnxGetOfflineStreamResultAsJson", Output),
            release: api!(
                c"SherpaOnnxDestroyOfflineStreamResultJson",
                unsafe extern "C" fn(*const c_char)
            ),
            destroy: api!(
                c"SherpaOnnxDestroyOfflineStream",
                unsafe extern "C" fn(Handle)
            ),
            free: api!(
                c"SherpaOnnxDestroyOfflineRecognizer",
                unsafe extern "C" fn(Handle)
            ),
            recognizer: std::ptr::null_mut(),
        };
        engine.recognizer = new(&cfg);
        if engine.recognizer.is_null() {
            return None;
        }
        Some(engine)
    }
    unsafe fn transcribe(&self, pcm: &[i16], rate: i32) -> Option<String> {
        let audio: Vec<_> = pcm.iter().map(|&x| x as f32 / 32768.).collect();
        let stream = (self.create)(self.recognizer);
        if stream.is_null() {
            return None;
        }
        (self.accept)(stream, rate, audio.as_ptr(), audio.len() as i32);
        (self.decode)(self.recognizer, stream);
        let raw = (self.json)(stream);
        let result = if raw.is_null() {
            None
        } else {
            let parsed =
                serde_json::from_slice::<serde_json::Value>(CStr::from_ptr(raw).to_bytes()).ok();
            (self.release)(raw);
            parsed.and_then(|v| v["text"].as_str().map(str::to_owned))
        };
        (self.destroy)(stream);
        result
    }
}

pub(super) struct Pass {
    rate: i32,
    pcm: Vec<i16>,
    too_long: bool,
    sense: Option<Sense>,
    apple: Option<PathBuf>,
}
impl Pass {
    pub fn new(rate: f64, preference: isize) -> Self {
        let mode = std::env::var("WALI_ASR").unwrap_or_else(|_| {
            match preference {
                1 => "sense",
                2 => "vosk",
                _ => "auto",
            }
            .into()
        });
        let apple = contents()
            .map(|p| p.join("MacOS/wali-apple-speech"))
            .filter(|p| p.is_file() && mode != "sense" && mode != "vosk");
        let sense = if mode == "vosk" {
            None
        } else {
            unsafe { Sense::load() }
        };
        eprintln!(
            "ASR: Apple helper={}, SenseVoice={}, Vosk preview",
            apple.is_some(),
            sense.is_some()
        );
        Self {
            rate: rate.round() as i32,
            pcm: Vec::new(),
            too_long: false,
            sense,
            apple,
        }
    }
    pub fn reset(&mut self) {
        self.pcm.clear();
        self.too_long = false
    }
    pub fn push(&mut self, pcm: &[i16]) {
        if self.too_long || (self.sense.is_none() && self.apple.is_none()) {
            return;
        }
        if self.pcm.len() + pcm.len() > self.rate as usize * 30 {
            self.too_long = true;
            self.pcm.clear();
        } else {
            self.pcm.extend_from_slice(pcm)
        }
    }
    pub fn finish(&mut self, options: &mut Vec<String>) {
        if let Some(pcm) = trim(&self.pcm, self.rate as usize) {
            let mut result = None;
            if let Some(path) = &self.apple {
                result = apple_decode(path, pcm, self.rate);
                if result.is_none() {
                    self.apple = None
                }
            }
            let engine = if result.is_some() {
                "Apple"
            } else {
                "SenseVoice"
            };
            if result.is_none()
                && let Some(sense) = &self.sense
            {
                result = unsafe { sense.transcribe(pcm, self.rate) };
            }
            if let Some(text) = result {
                let text = text.trim().trim_end_matches('。').trim();
                if !text.is_empty() {
                    eprintln!("ASR final: {engine}");
                    let text = technical_terms(command_consensus(text, options));
                    options.retain(|v| v != &text);
                    options.insert(0, text);
                }
            }
        }
        self.reset();
    }
}
// Restrict phonetic aliases to programming requests. In particular ROS and
// rost are real names, so a standalone token is never enough evidence.
fn technical_terms(text: &str) -> String {
    if !["用", "请用", "帮我用", "使用", "请使用"]
        .iter()
        .any(|v| text.starts_with(v))
        || ["输入", "搜索", "填写", "打开", "点击", "原文", "复制"]
            .iter()
            .any(|v| text.contains(v))
    {
        return text.into();
    }
    let mut sentence = text.to_owned();
    for protocol in ["HTTP", "HTTPS", "RPC", "gRPC"] {
        sentence = sentence.replace(&format!("{protocol}5务"), &format!("{protocol}服务"));
    }
    if ["HTTP服务", "HTTPS服务", "RPC服务", "Rust项目", "Cargo"]
        .iter()
        .any(|term| sentence.contains(term))
        && let Some((before, after)) = sentence.split_once('用')
    {
        let after = after.trim_start();
        for alias in ["rost", "rot"] {
            if let Some(rest) = after.strip_prefix(alias).map(str::trim_start)
                && ["写", "开发", "实现", "编写"]
                    .iter()
                    .any(|v| rest.starts_with(v))
            {
                return format!("{before}用 Rust {rest}");
            }
        }
    }
    sentence
}

// Only reconcile punctuation and 在/再 at the command boundary when a
// complete alternative agrees, including every character of the input payload.
fn command_consensus<'a>(text: &'a str, options: &'a [String]) -> &'a str {
    if !["打开", "启动", "切换到"]
        .iter()
        .any(|v| text.starts_with(v))
    {
        return text;
    }
    let Some((head, tail)) = text.split_once('，') else {
        return text;
    };
    if head.contains("输入") {
        return text;
    }
    let suffix = if let Some(rest) = tail.strip_prefix("然后再")
        && rest.contains("输入")
    {
        format!("然后在{rest}")
    } else if tail.starts_with("然后") || crate::navigation::baidu_request(tail).is_some() {
        tail.to_owned()
    } else {
        return text;
    };
    let joined = format!("{head}{suffix}");
    options
        .iter()
        .find(|s| **s == joined)
        .map_or(text, String::as_str)
}
fn trim(pcm: &[i16], rate: usize) -> Option<&[i16]> {
    let voiced = |x: &i16| x.unsigned_abs() >= 131;
    let start = pcm.iter().position(voiced)?;
    let end = pcm.iter().rposition(voiced)? + 1;
    (end - start >= rate / 5)
        .then(|| &pcm[start.saturating_sub(rate / 10)..(end + rate / 10).min(pcm.len())])
}

// The helper can be built with SDK 26 without raising the main app's deployment target.
fn apple_decode(path: &PathBuf, pcm: &[i16], rate: i32) -> Option<String> {
    use std::io::Write;
    let mut child = Command::new(path)
        .arg(rate.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let bytes: Vec<_> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
    let writer = std::thread::spawn(move || input.write_all(&bytes));
    let start = Instant::now();
    while !matches!(child.try_wait(), Ok(Some(_))) {
        if start.elapsed() > Duration::from_secs(4) {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().ok()?;
    writer.join().ok()?.ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    (output.status.success() && !text.trim().is_empty()).then_some(text)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn technical_aliases_need_context() {
        assert_eq!(
            technical_terms("用rost写一个HTTP5务"),
            "用 Rust 写一个HTTP服务"
        );
        for s in [
            "用rost写一封信",
            "用百度搜索HTTP5务",
            "在搜索框输入用rost写一个HTTP5务",
            "用 rot 写一个加密函数",
            "打开rost",
        ] {
            assert_eq!(technical_terms(s), s);
        }
    }
    #[test]
    fn consensus_preserves_literal_input() {
        let opts = vec!["打开访答然后在搜索框输入测试".into()];
        assert_eq!(
            command_consensus("打开访答，然后再搜索框输入测试", &opts),
            opts[0]
        );
        for text in [
            "打开访答，然后再搜索框输入测试二",
            "在搜索框输入打开访答，然后再搜索框输入测试",
        ] {
            assert_eq!(command_consensus(text, &opts), text);
        }
    }
    #[test]
    fn silence_and_short_impulses_are_skipped() {
        let mut data = vec![0; 16000];
        assert!(trim(&data, 16000).is_none());
        data[8000] = 500;
        assert!(trim(&data, 16000).is_none());
        data[4000] = 500;
        assert_eq!(trim(&data, 16000).unwrap().len(), 7201);
    }
}
