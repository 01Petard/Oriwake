// The audio callback only quantizes PCM and enqueues bounded packets. A worker owns
// the decoder for the lifetime of the microphone, including across dialogue turns.
mod config;
mod refine;
use super::*;
use std::{
    ffi::{CStr, CString, c_char, c_int},
    path::PathBuf,
    sync::{
        OnceLock,
        mpsc::{SyncSender, sync_channel},
    },
};
type Handle = *mut c_void;
type Output = unsafe extern "C" fn(Handle) -> *const c_char;
unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> Handle;
    fn dlsym(handle: Handle, symbol: *const c_char) -> Handle;
}
const LOAD: &str = "本地听写加载失败，请重新安装完整应用";
const DECODE: &str = "本地识别失败，请重新开麦";
fn contents() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?;
    let mac = path.parent()?;
    if mac.file_name()? != "MacOS" {
        return None;
    }
    Some(mac.parent()?.to_owned())
}
pub(super) fn bundled() -> bool {
    contents().is_some_and(|p| {
        p.join("Resources/vosk-model-cn-kaldi-multicn-0.15")
            .is_dir()
    })
}
struct Model {
    model: Handle,
    new: unsafe extern "C" fn(Handle, f32) -> Handle,
    alternatives: unsafe extern "C" fn(Handle, c_int),
    free: unsafe extern "C" fn(Handle),
    reset: unsafe extern "C" fn(Handle),
    accept: unsafe extern "C" fn(Handle, *const i16, c_int) -> c_int,
    partial: Output,
    result: Output,
    finish: Output,
}
// Vosk models are shared read-only between recognizers. Only the model and
// library live for the process lifetime. Decoder handles never cross threads.
unsafe impl Send for Model {}
unsafe impl Sync for Model {}
impl Model {
    unsafe fn load() -> Result<Self, &'static str> {
        let base = contents().ok_or(LOAD)?;
        let path =
            |s: &str| CString::new(base.join(s).as_os_str().as_encoded_bytes()).map_err(|_| LOAD);
        let lib = dlopen(path("Frameworks/libvosk.dylib")?.as_ptr(), 2 | 4 | 0x100); // NOW, LOCAL, FIRST
        if lib.is_null() {
            return Err(LOAD);
        }
        macro_rules! symbol {
            ($name:literal,$ty:ty) => {{
                let p = dlsym(lib, $name.as_ptr());
                if p.is_null() {
                    return Err(LOAD);
                }
                std::mem::transmute::<Handle, $ty>(p)
            }};
        }
        let log = symbol!(c"vosk_set_log_level", unsafe extern "C" fn(c_int));
        log(-1);
        let create = symbol!(
            c"vosk_model_new",
            unsafe extern "C" fn(*const c_char) -> Handle
        );
        let model = create(path("Resources/vosk-model-cn-kaldi-multicn-0.15")?.as_ptr());
        if model.is_null() {
            return Err(LOAD);
        }
        Ok(Self {
            model,
            new: symbol!(
                c"vosk_recognizer_new",
                unsafe extern "C" fn(Handle, f32) -> Handle
            ),
            alternatives: symbol!(
                c"vosk_recognizer_set_max_alternatives",
                unsafe extern "C" fn(Handle, c_int)
            ),
            free: symbol!(c"vosk_recognizer_free", unsafe extern "C" fn(Handle)),
            reset: symbol!(c"vosk_recognizer_reset", unsafe extern "C" fn(Handle)),
            accept: symbol!(
                c"vosk_recognizer_accept_waveform_s",
                unsafe extern "C" fn(Handle, *const i16, c_int) -> c_int
            ),
            partial: symbol!(c"vosk_recognizer_partial_result", Output),
            result: symbol!(c"vosk_recognizer_result", Output),
            finish: symbol!(c"vosk_recognizer_final_result", Output),
        })
    }
}
struct Decoder(&'static Model, Handle);
impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { (self.0.free)(self.1) }
    }
}
impl Decoder {
    fn create(rate: f64) -> Result<Self, &'static str> {
        static MODEL: OnceLock<Result<Model, &'static str>> = OnceLock::new();
        let model = MODEL
            .get_or_init(|| unsafe { Model::load() })
            .as_ref()
            .map_err(|e| *e)?;
        let decoder = unsafe { (model.new)(model.model, rate as f32) };
        if decoder.is_null() {
            return Err(LOAD);
        }
        unsafe { (model.alternatives)(decoder, 5) };
        Ok(Self(model, decoder))
    }
    fn feed(&mut self, pcm: &[i16]) -> Result<(Vec<String>, bool), &'static str> {
        let m = self.0;
        let (raw, done) = unsafe {
            match (m.accept)(self.1, pcm.as_ptr(), pcm.len() as c_int) {
                0 => ((m.partial)(self.1), false),
                1 => ((m.result)(self.1), true),
                _ => return Err(DECODE),
            }
        };
        Self::read(raw, done)
    }
    fn finish(&mut self) -> Result<Vec<String>, &'static str> {
        Self::read(unsafe { (self.0.finish)(self.1) }, true).map(|r| r.0)
    }
    fn read(raw: *const c_char, done: bool) -> Result<(Vec<String>, bool), &'static str> {
        if raw.is_null() {
            return Err(DECODE);
        }
        let result: serde_json::Value =
            serde_json::from_slice(unsafe { CStr::from_ptr(raw) }.to_bytes())
                .map_err(|_| DECODE)?;
        if !done {
            return Ok((
                vec![join_words(result["partial"].as_str().ok_or(DECODE)?)],
                false,
            ));
        }
        let options = result["alternatives"].as_array().ok_or(DECODE)?;
        let mut words = Vec::new();
        for item in options {
            let candidate = join_words(item["text"].as_str().ok_or(DECODE)?);
            if words.is_empty() || !candidate.is_empty() {
                words.push(candidate);
            }
        }
        Ok((words, true))
    }
}
fn join_words(raw: &str) -> String {
    let mut out = String::new();
    for word in raw.split_whitespace() {
        if out.ends_with(|c: char| c.is_ascii_alphanumeric())
            && word.starts_with(|c: char| c.is_ascii_alphanumeric())
        {
            out.push(' ')
        }
        out.push_str(word);
    }
    out
}
struct Packet {
    id: u64,
    len: usize,
    samples: [i16; 1024],
}
pub(super) struct Stream {
    pub id: u64,
    queue: SyncSender<Packet>,
    failed: Arc<AtomicBool>,
}
impl Stream {
    pub fn start(tx: UiSender, id: u64, rate: f64) -> Result<Self, &'static str> {
        Self::start_with_mode(tx, id, rate, 0)
    }
    pub fn start_with_mode(
        tx: UiSender,
        id: u64,
        rate: f64,
        mode: isize,
    ) -> Result<Self, &'static str> {
        if !(8000.0..=192000.).contains(&rate) {
            return Err("请切换麦克风，当前采样率不可用");
        }
        let (queue, rx) = sync_channel::<Packet>(((rate * 5.0 / 1024.).ceil() as usize).max(128));
        let failed = Arc::new(AtomicBool::new(false));
        let overflow = failed.clone();
        std::thread::Builder::new()
            .name("wali-asr".into())
            .spawn(move || {
                let mut turn = id;
                let run = || -> Result<(), &'static str> {
                    let mut decoder = Decoder::create(rate)?;
                    let mut pass = refine::Pass::new(rate, mode);
                    let mut last = String::new();
                    let max_leading_silence = (rate * 0.5) as usize;
                    let mut leading_silence = Some(0);
                    let _ = tx.send(Event::Listening(id));
                    for p in rx {
                        if overflow.load(Ordering::Acquire) {
                            return Err("音频积压，请重新开麦");
                        }
                        // An explicit mic-off drains the decoder to a draft only.
                        // The caller has already invalidated the live speech generation.
                        if p.len == 0 {
                            if p.id == turn
                                && let Ok(mut words) = decoder.finish()
                            {
                                pass.finish(&mut words);
                                let _ = tx.send(Event::StoppedDraft(turn + 1, words));
                            }
                            return Ok(());
                        }
                        if p.id != turn {
                            turn = p.id;
                            pass.reset();
                            unsafe { (decoder.0.reset)(decoder.1) };
                            last.clear();
                            leading_silence = Some(0);
                        }
                        let pcm = &p.samples[..p.len];
                        if let Some(buffered) = leading_silence.as_mut() {
                            if pcm.iter().all(|sample| sample.unsigned_abs() <= 8) {
                                // Long quiet intros can add a spurious first word. Keep
                                // some audio for context and leave in-utterance pauses intact.
                                if *buffered >= max_leading_silence {
                                    continue;
                                }
                                *buffered += pcm.len();
                            } else {
                                leading_silence = None;
                            }
                        }
                        pass.push(pcm);
                        let (mut options, done) = decoder.feed(pcm)?;
                        if done {
                            pass.finish(&mut options);
                        }
                        let first = options.first().map(String::as_str).unwrap_or("");
                        if done {
                            if !first.is_empty() || !last.is_empty() {
                                let _ = tx.send(Event::Speech(turn, options, true));
                            }
                            last.clear();
                            leading_silence = Some(0);
                        } else if !first.is_empty() && first != last {
                            last = first.to_owned();
                            let _ = tx.send(Event::Speech(turn, options, false));
                        }
                    }
                    Ok(())
                };
                if let Err(reason) = run() {
                    let _ = tx.send(Event::SpeechError(turn, reason.into()));
                }
            })
            .map_err(|_| LOAD)?;
        Ok(Self { id, queue, failed })
    }
    pub fn finish(&self) {
        let _ = self.queue.try_send(Packet {
            id: self.id,
            len: 0,
            samples: [0; 1024],
        });
    }
    pub fn push(&self, input: &[f32]) {
        for chunk in input.chunks(1024) {
            let mut p = Packet {
                id: self.id,
                len: chunk.len(),
                samples: [0; 1024],
            };
            for (dst, &sample) in p.samples.iter_mut().zip(chunk) {
                *dst = (sample * 32768.) as i16;
            }
            if self.queue.try_send(p).is_err() {
                self.failed.store(true, Ordering::Release);
                break;
            }
        }
    }
}

pub(in crate::native) fn check_command(path: &str, expected: Option<&str>) {
    let bytes = std::fs::read(path).expect("无法读取测试 PCM");
    assert!(!bytes.is_empty() && bytes.len().is_multiple_of(4));
    let samples: Vec<_> = bytes
        .chunks_exact(4)
        .map(|word| f32::from_le_bytes(word.try_into().unwrap()))
        .collect();
    let (tx, rx) = UiSender::channel();
    let stream = Stream::start(tx, 0, 48000.).expect("无法启动离线听写");
    let timeout = std::time::Duration::from_secs(10);
    assert!(matches!(rx.recv_timeout(timeout), Ok(Event::Listening(0))));
    let mut partial = false;
    for packet in std::iter::repeat_n(&[0.; 960][..], 15)
        .chain(samples.chunks(960))
        .chain(std::iter::repeat_n(&[0.; 960][..], 150))
    {
        stream.push(packet);
        std::thread::sleep(std::time::Duration::from_millis(20));
        for event in rx.try_iter() {
            match event {
                Event::Speech(0, options, true) => {
                    let raw = options.first().expect("离线听写没有最终结果");
                    let transcript = crate::navigation::spoken_app_name(raw);
                    assert!(partial, "没有收到实时转写");
                    let Some(expected) = expected else {
                        println!("{transcript}");
                        return;
                    };
                    assert_eq!(
                        transcript, expected,
                        "离线听写与预期不符，候选为 {options:?}"
                    );
                    let plan = crate::task::Plan::local(&transcript).expect("无法解析听写指令");
                    assert_eq!(
                        crate::navigation::route(&transcript),
                        crate::navigation::Route::Sequence
                    );
                    if raw.as_str() != transcript {
                        println!("原始听写「{raw}」");
                    }
                    println!("中文指令「{transcript}」 → {}", plan.summary());
                    return;
                }
                Event::Speech(0, _, false) => partial = true,
                Event::SpeechError(0, error) => panic!("{error}"),
                _ => {}
            }
        }
    }
    panic!("离线听写没有结束");
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn token_spacing() {
        assert_eq!(join_words(" 点 击 预览 "), "点击预览");
        assert_eq!(
            join_words("打开 Visual Studio 设置"),
            "打开Visual Studio设置"
        );
    }
}
