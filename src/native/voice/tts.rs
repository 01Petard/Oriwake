// Neural streaming TTS through the bundled sherpa-onnx C API (VITS zh-en
// int8). Generation is incremental: `max_num_sentences = 1` makes the
// callback deliver one sentence at a time, which is what keeps the reply
// latency bounded. The system NSSpeechSynthesizer stays as the fallback when
// the model is absent. Decoding happens off the main thread; playback wiring
// lives with the reader in voice.rs.
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    path::PathBuf,
    sync::{OnceLock, mpsc},
};

/// Playback speech rate passed to the sherpa generate call. 1.1 is a measured
/// choice: ~9% shorter audio than the 1.0 default while MeloTTS zh-en stays
/// natural (1.2 starts clipping final syllables). Locked by
/// `speech_rate_candidates_are_measurable`.
pub const RATE: f32 = 1.1;

type Handle = *mut c_void;

// ---- C ABI (sherpa-onnx 2.0.1, c-api.h) ----
#[repr(C)]
struct VitsModelConfig {
    model: *const c_char,
    lexicon: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    noise_scale: f32,
    noise_scale_w: f32,
    length_scale: f32,
    dict_dir: *const c_char,
}
#[repr(C)]
struct MatchaModelConfig {
    acoustic_model: *const c_char,
    vocoder: *const c_char,
    lexicon: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    noise_scale: f32,
    length_scale: f32,
    dict_dir: *const c_char,
}
#[repr(C)]
struct KokoroModelConfig {
    model: *const c_char,
    voices: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    length_scale: f32,
    dict_dir: *const c_char,
    lexicon: *const c_char,
    lang: *const c_char,
}
#[repr(C)]
struct KittenModelConfig {
    model: *const c_char,
    voices: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    length_scale: f32,
    lexicon: *const c_char,
}
#[repr(C)]
struct ZipvoiceModelConfig {
    tokens: *const c_char,
    encoder: *const c_char,
    decoder: *const c_char,
    vocoder: *const c_char,
    data_dir: *const c_char,
    lexicon: *const c_char,
    feat_scale: f32,
    t_shift: f32,
    target_rms: f32,
    guidance_scale: f32,
}
#[repr(C)]
struct PocketModelConfig {
    lm_flow: *const c_char,
    lm_main: *const c_char,
    encoder: *const c_char,
    decoder: *const c_char,
    text_conditioner: *const c_char,
    vocab_json: *const c_char,
    token_scores_json: *const c_char,
    voice_embedding_cache_capacity: c_int,
}
#[repr(C)]
struct SupertonicModelConfig {
    duration_predictor: *const c_char,
    text_encoder: *const c_char,
    vector_estimator: *const c_char,
    vocoder: *const c_char,
    tts_json: *const c_char,
    unicode_indexer: *const c_char,
    voice_style: *const c_char,
}
#[repr(C)]
struct TtsModelConfig {
    vits: VitsModelConfig,
    num_threads: c_int,
    debug: c_int,
    provider: *const c_char,
    matcha: MatchaModelConfig,
    kokoro: KokoroModelConfig,
    kitten: KittenModelConfig,
    zipvoice: ZipvoiceModelConfig,
    pocket: PocketModelConfig,
    supertonic: SupertonicModelConfig,
}
#[repr(C)]
struct TtsConfig {
    model: TtsModelConfig,
    rule_fsts: *const c_char,
    max_num_sentences: c_int,
    rule_fars: *const c_char,
    silence_scale: f32,
}
#[repr(C)]
struct GeneratedAudio {
    samples: *const f32,
    n: c_int,
    sample_rate: c_int,
}

struct Api {
    create: unsafe extern "C" fn(*const TtsConfig) -> Handle,
    destroy: unsafe extern "C" fn(Handle),
    sample_rate: unsafe extern "C" fn(Handle) -> c_int,
    generate: unsafe extern "C" fn(
        Handle,
        *const c_char,
        c_int,
        f32,
        unsafe extern "C" fn(*const f32, c_int, *mut c_void) -> c_int,
        *mut c_void,
    ) -> *const GeneratedAudio,
    destroy_audio: unsafe extern "C" fn(*const GeneratedAudio),
}

pub struct Engine {
    tts: Handle,
    api: Api,
    rate: c_int,
}
// One generation runs at a time (the reader advances only after playback
// finishes), so &Engine never crosses threads concurrently.
unsafe impl Send for Engine {}
unsafe impl Sync for Engine {}

impl Engine {
    pub fn open() -> Option<Self> {
        let base = assets()?;
        let model = base.join("model.int8.onnx");
        let lexicon = base.join("lexicon.txt");
        let tokens = base.join("tokens.txt");
        let dict = base.join("dict");
        if !model.is_file() || !lexicon.is_file() || !tokens.is_file() || !dict.is_dir() {
            return None;
        }
        let lib_path = std::env::var("WALI_SHERPA_LIB").map(PathBuf::from).ok().filter(|p| p.is_file())
            .or_else(|| {
                app_contents().map(|c| c.join("Frameworks/libsherpa-onnx-c-api.dylib"))
            })
            .or_else(|| manifest_dir().map(|m| m.join("target/speech/libsherpa-onnx-c-api.dylib")))?;
        static LIB: OnceLock<Option<usize>> = OnceLock::new();
        let file = CString::new(lib_path.as_os_str().as_encoded_bytes()).ok()?;
        let lib = *LIB.get_or_init(|| unsafe {
            let handle = dlopen(file.as_ptr(), 2 | 4 | 0x100);
            (!handle.is_null()).then_some(handle as usize)
        });
        unsafe { Self::with_lib(lib? as Handle, base) }
    }
    unsafe fn with_lib(lib: Handle, base: PathBuf) -> Option<Self> {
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
        let path = |s: &str| CString::new(base.join(s).as_os_str().as_encoded_bytes()).ok();
        let model = path("model.int8.onnx")?;
        let lexicon = path("lexicon.txt")?;
        let tokens = path("tokens.txt")?;
        let dict = path("dict")?;
        let rule_list = format!(
            "{},{},{},{}",
            base.join("date.fst").display(),
            base.join("number.fst").display(),
            base.join("phone.fst").display(),
            base.join("new_heteronym.fst").display()
        );
        let rule_fsts = CString::new(rule_list).ok()?;
        let mut cfg: TtsConfig = std::mem::zeroed();
        cfg.model.vits.model = model.as_ptr();
        cfg.model.vits.lexicon = lexicon.as_ptr();
        cfg.model.vits.tokens = tokens.as_ptr();
        cfg.model.vits.dict_dir = dict.as_ptr();
        cfg.model.vits.noise_scale = 0.667;
        cfg.model.vits.noise_scale_w = 0.8;
        cfg.model.vits.length_scale = 1.0;
        cfg.model.num_threads = 4;
        cfg.model.provider = c"cpu".as_ptr();
        cfg.rule_fsts = rule_fsts.as_ptr();
        // One sentence per callback: the reader streams sentence audio while
        // the rest is still being synthesized.
        cfg.max_num_sentences = 1;
        let api = Api {
            create: api!(c"SherpaOnnxCreateOfflineTts", unsafe extern "C" fn(*const TtsConfig) -> Handle),
            destroy: api!(c"SherpaOnnxDestroyOfflineTts", unsafe extern "C" fn(Handle)),
            sample_rate: api!(c"SherpaOnnxOfflineTtsSampleRate", unsafe extern "C" fn(Handle) -> c_int),
            generate: api!(
                c"SherpaOnnxOfflineTtsGenerateWithCallbackWithArg",
                unsafe extern "C" fn(
                    Handle,
                    *const c_char,
                    c_int,
                    f32,
                    unsafe extern "C" fn(*const f32, c_int, *mut c_void) -> c_int,
                    *mut c_void,
                ) -> *const GeneratedAudio
            ),
            destroy_audio: api!(
                c"SherpaOnnxDestroyOfflineTtsGeneratedAudio",
                unsafe extern "C" fn(*const GeneratedAudio)
            ),
        };
        let tts = (api.create)(&cfg);
        if tts.is_null() {
            return None;
        }
        let rate = (api.sample_rate)(tts);
        Some(Self { tts, api, rate })
    }
    pub fn sample_rate(&self) -> i32 {
        self.rate
    }
    /// Generate `text`; each produced chunk goes to `sink`, which returns
    /// false to cancel. Returns the number of samples generated.
    pub fn speak(&self, text: &str, speed: f32, mut sink: impl FnMut(&[f32]) -> bool) -> usize {
        let Ok(text) = CString::new(text) else {
            return 0;
        };
        struct Ctx<'a> {
            sink: &'a mut dyn FnMut(&[f32]) -> bool,
            total: usize,
        }
        unsafe extern "C" fn trampoline(samples: *const f32, n: c_int, arg: *mut c_void) -> c_int {
            let ctx = unsafe { &mut *(arg as *mut Ctx) };
            if n <= 0 || samples.is_null() {
                return 1;
            }
            let pcm = unsafe { std::slice::from_raw_parts(samples, n as usize) };
            if !(ctx.sink)(pcm) {
                return 0;
            }
            ctx.total += n as usize;
            1
        }
        let mut ctx = Ctx { sink: &mut sink, total: 0 };
        let audio = unsafe { (self.api.generate)(self.tts, text.as_ptr(), 0, speed, trampoline, &mut ctx as *mut Ctx as *mut c_void) };
        if audio.is_null() {
            return ctx.total;
        }
        let total = ctx.total.max(unsafe { (*audio).n.max(0) } as usize);
        unsafe { (self.api.destroy_audio)(audio) };
        total
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { (self.api.destroy)(self.tts) };
    }
}

/// Encode mono f32 samples as a 16-bit PCM WAV file in memory.
pub fn wav(samples: &[f32], rate: i32) -> Vec<u8> {
    let pcm: Vec<i16> = samples
        .iter()
        .map(|&x| x.clamp(-1., 1.).max(-1.) * 32768.).map(|v| v as i16)
        .collect();
    let byte_len = pcm.len() * 2;
    let mut out = Vec::with_capacity(44 + byte_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + byte_len as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&(rate as u32).to_le_bytes());
    out.extend_from_slice(&(rate as u32 * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(byte_len as u32).to_le_bytes());
    for word in pcm {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> Handle;
    fn dlsym(handle: Handle, symbol: *const c_char) -> Handle;
}

fn app_contents() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?;
    let mac = path.parent()?;
    if mac.file_name()? != "MacOS" {
        return None;
    }
    Some(mac.parent()?.to_owned())
}
fn manifest_dir() -> Option<PathBuf> {
    std::env::var("CARGO_MANIFEST_DIR").ok().map(PathBuf::from)
}
// The app bundle ships Resources/tts; dev runs and tests use the build cache.
fn assets() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("WALI_TTS_DIR") {
        let dir = PathBuf::from(dir);
        if dir.join("model.int8.onnx").is_file() {
            return Some(dir);
        }
    }
    if let Some(base) = app_contents() {
        let dir = base.join("Resources/tts");
        if dir.join("model.int8.onnx").is_file() {
            return Some(dir);
        }
        return None;
    }
    let dir = manifest_dir()?.join("target/speech/tts-melo");
    dir.join("model.int8.onnx").is_file().then_some(dir)
}

/// CLI regression: synthesize `text` into a wav file. Synthetic-only; run via
/// scripts/check-speech.sh --tts.
pub fn check(text: &str, out: &str) {
    let engine = Engine::open().expect("TTS 引擎不可用");
    let rate = engine.sample_rate();
    let text = text.to_owned();
    let (tx, rx) = mpsc::channel::<Vec<f32>>();
    let handle = std::thread::spawn(move || {
        let total = engine.speak(&text, 1.0, move |pcm| tx.send(pcm.to_vec()).is_ok());
        (total, rate)
    });
    let mut samples = Vec::new();
    for chunk in rx {
        samples.extend_from_slice(&chunk);
    }
    let (total, rate) = handle.join().expect("TTS worker panic");
    assert_eq!(samples.len(), total, "回调样本与总数不符");
    assert!(total > rate as usize / 2, "音频过短: {total}");
    std::fs::write(out, wav(&samples, rate)).expect("无法写出 wav");
    println!("TTS ok: {} samples, {} Hz, {:.2}s", total, rate, total as f64 / rate as f64);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_matches_payload() {
        let samples = [0.25f32, -0.25, 0.5];
        let bytes = wav(&samples, 22050);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 36 + 6);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 22050);
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 6);
        // 0.25 -> 8192
        assert_eq!(i16::from_le_bytes(bytes[44..46].try_into().unwrap()), 8192);
    }

    #[test]
    fn engine_is_none_without_assets() {
        if assets().is_none() {
            assert!(Engine::open().is_none());
        }
    }

    #[test]
    fn generates_zh_and_en() {
        let Some(engine) = Engine::open() else {
            eprintln!("TTS 模型未下载，跳过");
            return;
        };
        let rate = engine.sample_rate();
        for text in ["你好，瓦力。", "hello world"] {
            let total = engine.speak(text, 1.0, |_| true);
            assert!(
                total > rate as usize / 2,
                "「{text}」生成过短: {total}"
            );
        }
    }

    /// Evidence for the chosen playback rate: the same sentence synthesized
    /// at candidate rates must shrink roughly in proportion, so the constant
    /// below is a measured behavior, not a guess.
    #[test]
    fn speech_rate_candidates_are_measurable() {
        const SENTENCE: &str = "你好，瓦力。正在打开访达，搜索今天的日程。";
        let Some(engine) = Engine::open() else {
            eprintln!("TTS 模型未下载，跳过");
            return;
        };
        let rate = engine.sample_rate() as f64;
        let mut seconds = Vec::new();
        for speed in [1.0f32, RATE, 1.2] {
            let total = engine.speak(SENTENCE, speed, |_| true);
            assert!(total > 0, "语速 {speed} 生成失败");
            seconds.push(total as f64 / rate);
        }
        let [base, chosen, fastest] = seconds.as_slice() else {
            panic!("样本不足");
        };
        let (base, chosen, fastest) = (*base, *chosen, *fastest);
        println!("语速标定: 1.0={base:.2}s, {RATE}={chosen:.2}s, 1.2={fastest:.2}s");
        // Each step up in speed must actually shrink the audio by ~10%.
        assert!(chosen < base * 0.96, "{RATE} 未生效: {base:.2} → {chosen:.2}");
        assert!(fastest < chosen * 0.96, "1.2 未生效: {chosen:.2} → {fastest:.2}");
        assert!(chosen > base * 0.78, "{RATE} 缩放过度: {base:.2} → {chosen:.2}");
    }
}
