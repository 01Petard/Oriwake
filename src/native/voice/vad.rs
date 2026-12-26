// Silero VAD through the bundled sherpa-onnx C API. The tap thread stays
// allocation-free: it only queues bounded packets. A dedicated worker owns
// the detector, resamples to 16 kHz and publishes a single speaking flag.
// Missing model or library degrades to `None`; callers keep the energy
// onset path unchanged.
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

/// Silero speech probability gate. 0.55 (not the 0.5 default): with voice
/// processing active the mic only ever sees real speech, but AEC residual on
/// loud playback occasionally lands near 0.5 — the extra margin kills those
/// false barge-ins while true speech still scores >0.9. Verified by the
/// silence (0 segments) and synthetic-speech (1 segment) E2E checks.
pub(super) const THRESHOLD: f32 = 0.55;

// ---- C ABI (sherpa-onnx 2.0.1, c-api.h) ----
#[repr(C)]
struct SileroVadModelConfig {
    model: *const c_char,
    threshold: f32,
    min_silence_duration: f32,
    min_speech_duration: f32,
    window_size: c_int,
    max_speech_duration: f32,
}
// Ten VAD is never configured, but the struct must exist so that
// VadModelConfig offsets match the C header.
#[repr(C)]
struct TenVadModelConfig {
    model: *const c_char,
    threshold: f32,
    min_silence_duration: f32,
    min_speech_duration: f32,
    window_size: c_int,
    max_speech_duration: f32,
}
#[repr(C)]
struct VadModelConfig {
    silero_vad: SileroVadModelConfig,
    sample_rate: c_int,
    num_threads: c_int,
    provider: *const c_char,
    debug: c_int,
    ten_vad: TenVadModelConfig,
}
#[repr(C)]
struct SpeechSegment {
    start: i64,
    samples: *mut f32,
    n: c_int,
}

struct Api {
    create: unsafe extern "C" fn(*const VadModelConfig, f32) -> Handle,
    destroy: unsafe extern "C" fn(Handle),
    accept: unsafe extern "C" fn(Handle, *const f32, c_int),
    empty: unsafe extern "C" fn(Handle) -> c_int,
    detected: unsafe extern "C" fn(Handle) -> c_int,
    front: unsafe extern "C" fn(Handle) -> *const SpeechSegment,
    destroy_segment: unsafe extern "C" fn(*const SpeechSegment),
    pop: unsafe extern "C" fn(Handle),
    clear: unsafe extern "C" fn(Handle),
    reset: unsafe extern "C" fn(Handle),
    flush: unsafe extern "C" fn(Handle),
}

const WINDOW: usize = 512;

pub struct Segment {
    pub start: i64,
    pub samples: Vec<f32>,
}

pub struct Detector {
    vad: Handle,
    api: Api,
    pending: Vec<f32>,
    fed: usize,
}
// The decoder handle never crosses threads back: the worker owns the
// detector for its whole lifetime, exactly like the ASR decoder.
unsafe impl Send for Detector {}

impl Detector {
    pub fn open_dev(model: &PathBuf, lib: &PathBuf) -> Option<Self> {
        if !model.is_file() || !lib.is_file() {
            return None;
        }
        static LIB: OnceLock<Option<usize>> = OnceLock::new();
        let handle = *LIB.get_or_init(|| unsafe { dlopen_lib(lib) });
        unsafe { Self::with_lib(handle? as Handle, model) }
    }
    unsafe fn with_lib(lib: Handle, model: &PathBuf) -> Option<Self> {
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
        let model = CString::new(model.as_os_str().as_encoded_bytes()).ok()?;
        let mut cfg: VadModelConfig = std::mem::zeroed();
        cfg.silero_vad.model = model.as_ptr();
        cfg.silero_vad.threshold = THRESHOLD;
        cfg.silero_vad.min_silence_duration = 0.4;
        cfg.silero_vad.min_speech_duration = 0.25;
        cfg.silero_vad.max_speech_duration = 20.0;
        cfg.silero_vad.window_size = WINDOW as c_int;
        cfg.sample_rate = 16000;
        cfg.num_threads = 1;
        cfg.provider = c"cpu".as_ptr();
        let api = Api {
            create: api!(
                c"SherpaOnnxCreateVoiceActivityDetector",
                unsafe extern "C" fn(*const VadModelConfig, f32) -> Handle
            ),
            destroy: api!(
                c"SherpaOnnxDestroyVoiceActivityDetector",
                unsafe extern "C" fn(Handle)
            ),
            accept: api!(
                c"SherpaOnnxVoiceActivityDetectorAcceptWaveform",
                unsafe extern "C" fn(Handle, *const f32, c_int)
            ),
            empty: api!(c"SherpaOnnxVoiceActivityDetectorEmpty", unsafe extern "C" fn(Handle) -> c_int),
            detected: api!(
                c"SherpaOnnxVoiceActivityDetectorDetected",
                unsafe extern "C" fn(Handle) -> c_int
            ),
            front: api!(
                c"SherpaOnnxVoiceActivityDetectorFront",
                unsafe extern "C" fn(Handle) -> *const SpeechSegment
            ),
            destroy_segment: api!(
                c"SherpaOnnxDestroySpeechSegment",
                unsafe extern "C" fn(*const SpeechSegment)
            ),
            pop: api!(
                c"SherpaOnnxVoiceActivityDetectorPop",
                unsafe extern "C" fn(Handle)
            ),
            clear: api!(
                c"SherpaOnnxVoiceActivityDetectorClear",
                unsafe extern "C" fn(Handle)
            ),
            reset: api!(
                c"SherpaOnnxVoiceActivityDetectorReset",
                unsafe extern "C" fn(Handle)
            ),
            flush: api!(
                c"SherpaOnnxVoiceActivityDetectorFlush",
                unsafe extern "C" fn(Handle)
            ),
        };
        // 30 s of buffering matches the header example; segments are drained
        // continuously so the buffer never fills.
        let vad = (api.create)(&cfg, 30.0);
        if vad.is_null() {
            return None;
        }
        Some(Self {
            vad,
            api,
            pending: Vec::with_capacity(WINDOW),
            fed: 0,
        })
    }
    pub fn feed(&mut self, samples: &[f32]) {
        self.pending.extend_from_slice(samples);
        self.fed += samples.len();
        for window in self.pending.chunks(WINDOW) {
            if window.len() == WINDOW {
                unsafe { (self.api.accept)(self.vad, window.as_ptr(), WINDOW as c_int) };
            }
        }
        // Keep the trailing partial window for the next feed.
        let whole = self.pending.len() / WINDOW * WINDOW;
        self.pending.drain(..whole);
    }
    pub fn speaking(&self) -> bool {
        unsafe { (self.api.detected)(self.vad) != 0 }
    }
    pub fn drain(&mut self) -> Vec<Segment> {
        let mut out = Vec::new();
        unsafe {
            while (self.api.empty)(self.vad) == 0 {
                let segment = (self.api.front)(self.vad);
                if segment.is_null() {
                    break;
                }
                let s = &*segment;
                if s.n > 0 && !s.samples.is_null() {
                    out.push(Segment {
                        start: s.start,
                        samples: std::slice::from_raw_parts(s.samples, s.n as usize).to_vec(),
                    });
                }
                (self.api.destroy_segment)(segment);
                (self.api.pop)(self.vad);
            }
        }
        out
    }
    pub fn reset(&mut self) {
        self.pending.clear();
        self.fed = 0;
        unsafe { (self.api.reset)(self.vad) };
    }
    pub fn flush(&mut self) {
        if !self.pending.is_empty() {
            let mut tail = std::mem::take(&mut self.pending);
            tail.resize(WINDOW, 0.);
            unsafe { (self.api.accept)(self.vad, tail.as_ptr(), WINDOW as c_int) };
        }
        unsafe { (self.api.flush)(self.vad) };
    }
    pub fn total_fed(&self) -> usize {
        self.fed
    }
}
impl Drop for Detector {
    fn drop(&mut self) {
        unsafe { (self.api.destroy)(self.vad) };
    }
}

unsafe fn dlopen_lib(path: &PathBuf) -> Option<usize> {
    let file = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let handle = dlopen(file.as_ptr(), 2 | 4 | 0x100); // NOW, LOCAL, FIRST
    (!handle.is_null()).then_some(handle as usize)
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
// The app bundle ships Resources/vad/silero_vad.onnx. Dev runs and tests
// fall back to the build cache and an explicit override.
pub fn locate_model() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("WALI_VAD_MODEL") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(base) = app_contents() {
        let path = base.join("Resources/vad/silero_vad.onnx");
        if path.is_file() {
            return Some(path);
        }
    }
    let manifest = std::env::var("CARGO_MANIFEST_DIR").ok()?;
    let path = PathBuf::from(manifest).join("target/speech/silero_vad.onnx");
    path.is_file().then_some(path)
}
fn locate_lib() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("WALI_SHERPA_LIB") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(base) = app_contents() {
        let path = base.join("Frameworks/libsherpa-onnx-c-api.dylib");
        if path.is_file() {
            return Some(path);
        }
    }
    let manifest = std::env::var("CARGO_MANIFEST_DIR").ok()?;
    let path = PathBuf::from(manifest).join("target/speech/libsherpa-onnx-c-api.dylib");
    path.is_file().then_some(path)
}

// The microphone taps at 44.1-96 kHz; Silero only accepts 16 kHz.
pub struct Decimator {
    src: f64,
    dst: f64,
    pos: f64,
    prev: f32,
    primed: bool,
}
impl Decimator {
    pub fn new(src: f64, dst: f64) -> Self {
        Self {
            src,
            dst,
            pos: 0.,
            prev: 0.,
            primed: false,
        }
    }
    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        if self.src <= self.dst {
            return input.to_vec();
        }
        let step = self.src / self.dst;
        let mut out = Vec::with_capacity((input.len() as f64 / step + 2.) as usize);
        for &sample in input {
            if !self.primed {
                self.primed = true;
                self.prev = sample;
                continue;
            }
            // Walk the interpolation phase across each new sample pair.
            while self.pos <= 1. {
                let value = self.prev + (sample - self.prev) * self.pos as f32;
                out.push(value);
                self.pos += step;
            }
            self.pos -= 1.;
            self.prev = sample;
        }
        out
    }
}

enum Packet {
    Reset,
    Audio {
        len: usize,
        buf: [f32; 2048],
    },
}

// One worker per open microphone. The tap enqueues bounded packets without
// allocating; the worker owns the detector for the mic lifetime.
#[derive(Clone)]
pub struct Gate {
    queue: SyncSender<Packet>,
    speaking: Arc<AtomicBool>,
}
impl Gate {
    pub fn start(src_rate: f64) -> Option<Self> {
        let model = locate_model()?;
        let lib = locate_lib()?;
        let mut detector = Detector::open_dev(&model, &lib)?;
        let (queue, rx) = sync_channel::<Packet>(64);
        let speaking = Arc::new(AtomicBool::new(false));
        let flag = speaking.clone();
        let mut decimator = Decimator::new(src_rate, 16000.);
        std::thread::Builder::new()
            .name("wali-vad".into())
            .spawn(move || {
                for packet in rx {
                    match packet {
                        Packet::Reset => {
                            decimator = Decimator::new(src_rate, 16000.);
                            detector.reset();
                            flag.store(false, Ordering::Release);
                        }
                        Packet::Audio { len, buf } => {
                            let pcm = decimator.push(&buf[..len]);
                            detector.feed(&pcm);
                            let speech = detector.speaking();
                            if flag.swap(speech, Ordering::AcqRel) != speech {
                                eprintln!("VAD speaking: {speech}");
                            }
                            // Segments are drained to keep the ring buffer
                            // flowing; consumers read the flag, not audio.
                            let _ = detector.drain();
                        }
                    }
                }
            })
            .ok()?;
        Some(Self { queue, speaking })
    }
    pub fn push(&self, samples: &[f32]) {
        for chunk in samples.chunks(2048) {
            let mut packet = Packet::Audio {
                len: chunk.len(),
                buf: [0f32; 2048],
            };
            if let Packet::Audio { len, buf } = &mut packet {
                buf[..chunk.len()].copy_from_slice(chunk);
                *len = chunk.len();
            }
            if self.queue.try_send(packet).is_err() {
                return; // Backpressure: drop audio, the flag self-corrects.
            }
        }
    }
    pub fn reset(&self) {
        let _ = self.queue.try_send(Packet::Reset);
    }
    pub fn speaking(&self) -> bool {
        self.speaking.load(Ordering::Acquire)
    }
}

/// CLI regression: transcribe-level check that a f32le recording contains
/// speech. Synthetic audio only; run via scripts/check-speech.sh --vad.
pub fn check(path: &str, expect_speech: bool) {
    let bytes = std::fs::read(path).expect("无法读取测试 PCM");
    assert!(!bytes.is_empty() && bytes.len().is_multiple_of(4));
    let samples: Vec<_> = bytes
        .chunks_exact(4)
        .map(|word| f32::from_le_bytes(word.try_into().unwrap()))
        .collect();
    let model = locate_model().expect("缺少 silero_vad.onnx");
    let lib = locate_lib().expect("缺少 libsherpa-onnx-c-api.dylib");
    let mut detector = Detector::open_dev(&model, &lib).expect("无法加载 VAD");
    let mut decimator = Decimator::new(48000., 16000.);
    let pcm = decimator.push(&samples);
    detector.feed(&pcm);
    detector.flush();
    let segments = detector.drain();
    let voiced: Vec<_> = segments
        .iter()
        .filter(|s| s.samples.len() >= 16000 / 5)
        .collect();
    let total: usize = segments.iter().map(|s| s.samples.len()).sum();
    println!(
        "VAD segments: {} voiced: {} samples: {total} fed: {}",
        segments.len(),
        voiced.len(),
        detector.total_fed()
    );
    if expect_speech {
        assert!(
            !voiced.is_empty(),
            "VAD 没有检出语音段，段数 {}",
            segments.len()
        );
    } else {
        assert!(
            voiced.is_empty(),
            "静音被误判为语音段 {}",
            segments.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimator_keeps_rate_and_pitch() {
        // 1 s of 440 Hz sine at 48 kHz down to 16 kHz stays 440 Hz.
        let rate = 48000.;
        let input: Vec<f32> = (0..rate as usize)
            .map(|i| (i as f32 * 440. * std::f32::consts::TAU / rate as f32).sin())
            .collect();
        let mut decimator = Decimator::new(rate, 16000.);
        let out = decimator.push(&input);
        assert_eq!(out.len(), 16000);
        let crossings = out
            .windows(2)
            .filter(|w| w[0] <= 0. && w[1] > 0.)
            .count();
        assert_eq!(crossings, 440, "频率漂移");
    }

    #[test]
    fn passthrough_when_rates_match() {
        let mut decimator = Decimator::new(16000., 16000.);
        let input = vec![0.5f32; 1000];
        assert_eq!(decimator.push(&input), input);
    }

    #[test]
    fn arbitrary_chunks_buffer_to_windows() {
        // Without a library, Detector cannot be constructed; verify the
        // windowing math that Detector::feed relies on.
        let mut pending: Vec<f32> = Vec::new();
        let mut windows = 0;
        let chunks: Vec<Vec<f32>> = vec![
            vec![1.; 300],
            vec![2.; 700],
            vec![3.; 100],
            vec![0.; 440],
        ];
        for chunk in &chunks {
            pending.extend_from_slice(chunk);
            let whole = pending.len() / WINDOW * WINDOW;
            windows += whole / WINDOW;
            pending.drain(..whole);
        }
        assert_eq!(windows, 3);
        // 1540 samples = 3 windows of 512 with 4 samples left over.
        assert_eq!(pending.len(), 4);
    }

    #[test]
    fn gate_is_none_without_model() {
        // In a clean checkout without the model the gate must degrade
        // instead of failing the microphone path.
        if locate_model().is_none() {
            assert!(Gate::start(48000.).is_none());
        }
    }

    #[test]
    fn silence_stays_silent() {
        let Some(model) = locate_model() else {
            eprintln!("silero_vad.onnx 未下载，跳过");
            return;
        };
        let Some(lib) = locate_lib() else {
            eprintln!("libsherpa-onnx-c-api.dylib 不在构建缓存，跳过");
            return;
        };
        let mut detector = Detector::open_dev(&model, &lib).expect("VAD 加载失败");
        for _ in 0..50 {
            detector.feed(&[0.; WINDOW]);
        }
        assert!(!detector.speaking());
        assert!(detector.drain().is_empty());
    }
}
