pub(super) mod input;
pub(super) mod tts;
pub(super) mod vad;
mod offline;
use super::*;
pub(super) use offline::check_command;

unsafe fn microphone(tx: UiSender, id: u64) {
    let grant = RcBlock::new(move |allowed: Bool| {
        let _ = tx.send(Event::Auth(id, allowed.as_bool()));
    });
    let _: () = msg_send![class!(AVCaptureDevice),requestAccessForMediaType:&*ns("soun"),completionHandler:&*grant];
}
pub unsafe fn authorize(tx: UiSender, id: u64) {
    if offline::bundled() {
        return microphone(tx, id);
    }
    let block = RcBlock::new(move |status: isize| {
        if status == 3 {
            microphone(tx.clone(), id)
        } else {
            let _ = tx.send(Event::SpeechError(
                id,
                "请在隐私与安全性中允许语音识别".into(),
            ));
        }
    });
    let _: () = msg_send![class!(SFSpeechRecognizer),requestAuthorization:&*block];
}
enum Destination {
    Offline(offline::Stream),
    Apple(Retained<AnyObject>),
    Doubao(Arc<crate::realtime::doubao::Client>),
}
struct Apple {
    task: Retained<AnyObject>,
    recognizer: Retained<AnyObject>,
}
// The only cross-thread operation on the request is Apple's audio tap append.
// The main thread swaps it atomically under the mutex; audio never waits on a lock.
struct AudioSink {
    destination: Destination,
    onset: crate::onset::Onset,
}
use std::sync::atomic::{AtomicBool, Ordering};
// The AVAudioEngine tap owns a reference until removeTapOnBus. The request
// is kept alive during each append, including when a turn is cancelled.
unsafe impl Send for AudioSink {}
use std::sync::{Arc, Mutex};
pub struct Listener {
    engine: Retained<AnyObject>,
    apple: Option<Apple>,
    sink: Arc<Mutex<AudioSink>>,
    pub processed: bool,
    meter: Arc<input::Meter>,
    volume: f64,
    last_frame: Instant,
    last_audio: Option<Instant>,
    ready: bool,
    heard: bool,
    hint: &'static str,
    // 看门狗复活标记：仅允许重启输入引擎一次，连续失败仍判定麦克风故障。
    revived: bool,
    onset: Arc<AtomicBool>,
    gate: Option<vad::Gate>,
    doubao: bool,
}
impl Listener {
    pub fn doubao_client(&self) -> Option<Arc<crate::realtime::doubao::Client>> {
        if !self.doubao {
            return None;
        }
        match self.sink.lock() {
            Ok(s) => match &s.destination {
                Destination::Doubao(client) => Some(client.clone()),
                _ => None,
            },
            Err(_) => None,
        }
    }
    pub fn is_doubao(&self) -> bool {
        self.doubao
    }
    // 下行播放器复用本引擎做全双工（见 PcmPlayer::bind 注释）。
    pub fn engine_handle(&self) -> Retained<AnyObject> {
        self.engine.clone()
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![&*self.engine, stop];
            let input: Obj = msg_send![&*self.engine, inputNode];
            let _: () = msg_send![input,removeTapOnBus:0usize];
            if let Some(apple) = &self.apple {
                let _: () = msg_send![&*apple.task, cancel];
            }
            if self.doubao && let Ok(s) = self.sink.lock()
                && let Destination::Doubao(client) = &s.destination
            {
                client.close();
            }
        }
    }
}
unsafe fn request() -> Retained<AnyObject> {
    let req: Retained<AnyObject> = msg_send![class!(SFSpeechAudioBufferRecognitionRequest), new];
    let _: () = msg_send![&*req,setRequiresOnDeviceRecognition:Bool::YES];
    let _: () = msg_send![&*req,setShouldReportPartialResults:Bool::YES];
    req
}
unsafe fn recognize(r: &AnyObject, req: &AnyObject, tx: UiSender, id: u64) -> Retained<AnyObject> {
    let ended = AtomicBool::new(false);
    let cb = RcBlock::new(move |res: Obj, err: Obj| {
        if ended.load(Ordering::Acquire) {
            return;
        }
        if !res.is_null() {
            let tr: Obj = msg_send![res, bestTranscription];
            let string: *const NSString = msg_send![tr, formattedString];
            let done: Bool = msg_send![res, isFinal];
            if done.as_bool() {
                ended.store(true, Ordering::Release);
            }
            if !string.is_null() {
                let _ = tx.send(Event::Speech(
                    id,
                    vec![(*string).to_string()],
                    done.as_bool(),
                ));
            }
        }
        if !err.is_null() && !ended.swap(true, Ordering::AcqRel) {
            let domain: *const NSString = msg_send![err, domain];
            let code: isize = msg_send![err, code];
            let _ = tx.send(Event::SpeechError(
                id,
                apple_error(&(*domain).to_string(), code),
            ));
        }
    });

    msg_send![r,recognitionTaskWithRequest:req,resultHandler:&*cb]
}
fn apple_error(domain: &str, code: isize) -> String {
    let reason = match (domain, code) {
        ("kAFAssistantErrorDomain", 1101 | 1107) => "系统听写连接失效，请使用完整离线版",
        ("kAFAssistantErrorDomain", 1110) => "未听清，请重新开麦",
        ("kAFAssistantErrorDomain", 1700) => "请允许语音识别",
        ("kLSRErrorDomain", 102) => "请安装中文听写资源",
        ("kLSRErrorDomain", 201) => "请在键盘设置中启用听写",
        _ => "系统听写失败，请重新开麦",
    };
    format!("{reason} · {code}")
}
impl Listener {
    pub fn finish_draft(&self) {
        if let Ok(s) = self.sink.lock()
            && let Destination::Offline(stream) = &s.destination
        {
            stream.finish();
        }
    }
    pub fn offline(&self) -> bool {
        !self.doubao && self.apple.is_none()
    }
    // 音频会话被重整（外放开启/设备切换）后输入 tap 可能停摆：重启引擎尝试
    // 恢复麦克风帧，成功后重置看门狗计时，避免误杀整个语音会话。
    pub unsafe fn revive_input(&mut self) -> bool {
        let ok: Bool = msg_send![&*self.engine, startAndReturnError: std::ptr::null_mut::<Obj>()];
        if ok.as_bool() {
            self.last_frame = Instant::now();
        }
        ok.as_bool()
    }
    pub fn level(&self) -> f64 {
        self.volume
    }
    pub unsafe fn renew(&mut self, tx: UiSender, id: u64) {
        if self.doubao {
            return;
        }
        let mut s = self.sink.lock().unwrap();
        s.onset = crate::onset::Onset::default();
        self.onset.store(false, Ordering::Release);
        if let Some(gate) = &self.gate {
            gate.reset();
        }
        match &mut s.destination {
            Destination::Offline(stream) => stream.id = id,
            Destination::Doubao(_) => {}
            Destination::Apple(old) => {
                let req = request();
                *old = req.clone();
                drop(s);
                let apple = self.apple.as_mut().unwrap();
                let _: () = msg_send![&*apple.task, cancel];
                apple.task = recognize(&apple.recognizer, &req, tx, id);
            }
        }
    }
}
unsafe fn system_recognizer() -> Result<Retained<AnyObject>, &'static str> {
    let locale: Obj = msg_send![class!(NSLocale),localeWithLocaleIdentifier:&*ns("zh-CN")];
    let r: Allocated<AnyObject> = msg_send![class!(SFSpeechRecognizer), alloc];
    let r: Option<Retained<AnyObject>> = msg_send![r,initWithLocale:locale];
    let r = r.ok_or("系统中文语音不可用")?;
    let supported: Bool = msg_send![&*r, supportsOnDeviceRecognition];
    if !supported.as_bool() {
        return Err("请先安装 macOS 中文听写资源");
    }

    Ok(r)
}
pub unsafe fn listen(tx: UiSender, id: u64, duplex: bool) -> Result<Listener, &'static str> {
    let engine: Retained<AnyObject> = msg_send![class!(AVAudioEngine), new];
    let input: Obj = msg_send![&*engine, inputNode];
    let processed = duplex && {
        let ok: Bool =
            msg_send![input,setVoiceProcessingEnabled:Bool::YES,error:std::ptr::null_mut::<Obj>()];
        ok.as_bool()
    };
    let format: Obj = msg_send![input,outputFormatForBus:0usize];
    if format.is_null() {
        return Err("无法读取麦克风格式");
    }
    let channels: u32 = msg_send![format, channelCount];
    let rate: f64 = msg_send![format, sampleRate];
    if channels == 0 || rate <= 0. {
        return Err("麦克风不可用");
    }
    let interleaved: Bool = msg_send![format, isInterleaved];
    let (destination, apple) = if offline::bundled() {
        let kind: usize = msg_send![format, commonFormat];
        if kind != 1 || interleaved.as_bool() {
            return Err("请切换至内建麦克风，当前格式不可用");
        }
        (
            Destination::Offline(offline::Stream::start_with_mode(
                tx,
                id,
                rate,
                msg_send![defaults(),integerForKey:&*ns("asrMode")],
            )?),
            None,
        )
    } else {
        let recognizer = system_recognizer()?;
        let req = request();
        let task = recognize(&recognizer, &req, tx, id);
        (Destination::Apple(req), Some(Apple { task, recognizer }))
    };
    let sink = Arc::new(Mutex::new(AudioSink {
        destination,
        onset: Default::default(),
    }));
    let onset = Arc::new(AtomicBool::new(false));
    let signal = onset.clone();
    let detect = processed && !interleaved.as_bool();
    // The gate only runs with voice processing: with AEC the detector sees
    // echo-suppressed input, so speech during playback is a real interrupt.
    let gate = if detect { vad::Gate::start(rate) } else { None };
    let level = Arc::new(input::Meter::default());
    let meter = level.clone();
    let writer = sink.clone();
    let pusher = gate.clone();
    let tap = RcBlock::new(move |pcm: Obj, _: Obj| {
        let samples = if interleaved.as_bool() {
            &[][..]
        } else {
            channel(&*pcm)
        };
        meter.measure(samples);
        if let Some(gate) = &pusher {
            gate.push(samples);
        }
        if let Ok(mut s) = writer.try_lock() {
            if detect && s.onset.feed(samples, rate) {
                signal.store(true, Ordering::Release)
            }
            match &s.destination {
                Destination::Apple(req) => {
                    let _: () = msg_send![&**req,appendAudioPCMBuffer:pcm];
                }
                Destination::Offline(stream) => stream.push(samples),
                Destination::Doubao(client) => client.send_audio(samples, rate as u32),
            }
        }
    });
    let _: () =
        msg_send![input,installTapOnBus:0usize,bufferSize:1024u32,format:format,block:&*tap];
    let ok: Bool = msg_send![&*engine,startAndReturnError:std::ptr::null_mut::<Obj>()];
    if !ok.as_bool() {
        let _: () = msg_send![input,removeTapOnBus:0usize];
        return Err("无法启用麦克风，请检查权限或关闭插话选项");
    }

    Ok(Listener {
        engine,
        apple,
        sink,
        processed,
        meter: level,
        volume: 0.,
        last_frame: Instant::now(),
        last_audio: None,
        ready: false,
        heard: false,
        hint: "",
        revived: false,
        onset,
        gate,
        doubao: false,
    })
}
pub unsafe fn authorize_doubao(tx: UiSender, id: u64) {
    microphone(tx, id);
}
// 豆包全双工：同一套麦克风采集，但音频直接以 16k 上行给实时模型；
// 系统 voice processing 负责回声消除，避免模型听到自己的播报。
pub unsafe fn listen_doubao(
    tx: UiSender,
    id: u64,
    key: String,
    voice: String,
    instructions: String,
) -> Result<Listener, &'static str> {
    let engine: Retained<AnyObject> = msg_send![class!(AVAudioEngine), new];
    let input: Obj = msg_send![&*engine, inputNode];
    let processed: Bool =
        msg_send![input,setVoiceProcessingEnabled:Bool::YES,error:std::ptr::null_mut::<Obj>()];
    if !processed.as_bool() {
        return Err("豆包实时语音需要系统回声消除，请检查麦克风输入后重试");
    }
    let format: Obj = msg_send![input,outputFormatForBus:0usize];
    if format.is_null() {
        return Err("无法读取麦克风格式");
    }
    let channels: u32 = msg_send![format, channelCount];
    let rate: f64 = msg_send![format, sampleRate];
    if channels == 0 || rate <= 0. {
        return Err("麦克风不可用");
    }
    let interleaved: Bool = msg_send![format, isInterleaved];
    if interleaved.as_bool() {
        return Err("请切换至内建麦克风，当前格式不可用");
    }
    let client = Arc::new(crate::realtime::doubao::Client::start(
        move |event| {
            let _ = tx.send(Event::Doubao(id, event));
        },
        key,
        voice,
        instructions,
    ));
    let sink = Arc::new(Mutex::new(AudioSink {
        destination: Destination::Doubao(client),
        onset: Default::default(),
    }));
    let onset = Arc::new(AtomicBool::new(false));
    let level = Arc::new(input::Meter::default());
    let meter = level.clone();
    let writer = sink.clone();
    let tap = RcBlock::new(move |pcm: Obj, _: Obj| {
        let samples = channel(&*pcm);
        meter.measure(samples);
        if let Ok(s) = writer.try_lock()
            && let Destination::Doubao(client) = &s.destination
        {
            client.send_audio(samples, rate as u32);
        }
    });
    let _: () =
        msg_send![input,installTapOnBus:0usize,bufferSize:1024u32,format:format,block:&*tap];
    let ok: Bool = msg_send![&*engine,startAndReturnError:std::ptr::null_mut::<Obj>()];
    if !ok.as_bool() {
        let _: () = msg_send![input,removeTapOnBus:0usize];
        return Err("无法启用麦克风，请检查权限或关闭插话选项");
    }
    Ok(Listener {
        engine,
        apple: None,
        sink,
        processed: true,
        meter: level,
        volume: 0.,
        last_frame: Instant::now(),
        last_audio: None,
        ready: false,
        heard: false,
        hint: "",
        revived: false,
        onset,
        gate: None,
        doubao: true,
    })
}
// Rerank only equivalent single-command alternatives. Never turn a question,
// negation or multi-step instruction into a click.
fn choose<'a>(options: &'a [String], targets: &[&str]) -> &'a str {
    let first = options.first().map(String::as_str).unwrap_or("");
    let Some(verb) = ["点击", "定位", "找到", "请点击", "帮我点击", "请帮我点击"]
        .into_iter()
        .find(|v| first.starts_with(v))
    else {
        return first;
    };
    let label = &first[verb.len()..];
    if label.is_empty()
        || label.contains(['，', ',', '。', '？', '?', '不', '别'])
        || label.contains("然后")
        || label.contains("接着")
        || targets.contains(&label)
    {
        return first;
    }
    let mut choice = None;
    for other in options.iter().skip(1) {
        if let Some(candidate) = other.strip_prefix(verb)
            && candidate.chars().count() == label.chars().count()
            && targets.contains(&candidate)
        {
            if choice.is_some_and(|prev| prev != other.as_str()) {
                return first;
            }
            choice = Some(other.as_str());
        }
    }
    choice.unwrap_or(first)
}

pub(super) struct Draft {
    pub text: String,
    pub changed: Instant,
    pub inline: bool,
}
pub(super) fn speech_fragment(s: &str) -> bool {
    let words = s.trim_matches(|c: char| c.is_whitespace() || "，。！？、…,.!?".contains(c));
    words.is_empty()
        || (words.chars().count() == 1
            && !matches!(
                crate::intent::classify(words),
                crate::intent::Act::Stop
                    | crate::intent::Act::Pause
                    | crate::intent::Act::Resume
                    | crate::intent::Act::Ack
                    | crate::intent::Act::Correction(_)
            ))
        || words.chars().all(|c| "嗯呃啊哦唔欸".contains(c))
        || (words.chars().count() <= 3
            && words
                .chars()
                .all(|c| c.is_ascii_digit() || "零〇一二两三四五六七八九十".contains(c)))
}
// Local endpoint detection depends on the bundled recognizer emitting a final.
// A noisy room can keep that final from arriving; once the partial has stopped
// changing past the recognizer's endpoint window, the draft still counts as a
// complete spoken request so the recognized command actually executes.
pub(super) fn draft_timed_out(offline: bool, since_partial_ms: u128) -> bool {
    since_partial_ms > if offline { 1300 } else { 650 }
}
// The spoken-reply output path. MeloTTS runs on a small pool of background
// workers; each worker streams PCM chunks back as they are synthesized and
// the main thread feeds a single AVAudioPlayerNode, so consecutive sentences
// queue without waiting for each synthesis to finish. The system synthesizer
// remains the fallback when the model is missing. `speak` never blocks the
// main thread.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::mpsc;

const TTS_WORKERS: usize = 2;
// Start speaking only once this much audio is buffered, or shortly after a
// short reply has fully rendered, so a small first chunk never starves.
const PREBUFFER_SECS: f64 = 0.6;
const IDLE_START_MS: u128 = 350;
const MAX_SYNTH_JOBS: usize = 4;
const MAX_PENDING_BUFFERS: usize = 12;

enum WorkerMsg {
    Ready { ok: bool, worker: usize },
    Chunk { seq: u64, epoch: u64, rate: i32, samples: Vec<f32> },
    Finished { seq: u64, epoch: u64 },
}
struct Job {
    seq: u64,
    epoch: u64,
    text: String,
}
struct SynthPool {
    tx: mpsc::Sender<Job>,
}
struct JobState {
    seq: u64,
    text: String,
    done: bool,
    queued: Vec<(Vec<f32>, i32)>,
}
struct AudioOut {
    engine: Retained<AnyObject>,
    node: Retained<AnyObject>,
    format: Retained<AnyObject>,
    rate: i32,
    running: bool,
    // 引擎由外部持有（豆包输入引擎）：halt 只停播放节点，不动引擎与麦克风 tap。
    shared: bool,
}
impl AudioOut {
    unsafe fn open(rate: i32, shared: Option<Retained<AnyObject>>) -> Option<Self> {
        let borrowed = shared.is_some();
        let engine = match shared {
            Some(engine) => engine,
            None => msg_send![class!(AVAudioEngine), new],
        };
        let node: Retained<AnyObject> = msg_send![class!(AVAudioPlayerNode), new];
        let alloc: Allocated<AnyObject> = msg_send![class!(AVAudioFormat), alloc];
        let format: Option<Retained<AnyObject>> =
            msg_send![alloc, initStandardFormatWithSampleRate: rate as f64, channels: 1u32];
        let format = format?;
        let _: () = msg_send![&*engine, attachNode:&*node];
        let mixer: Obj = msg_send![&*engine, mainMixerNode];
        if mixer.is_null() {
            return None;
        }
        let _: () = msg_send![&*engine, connect:&*node to:mixer format:&*format];
        let ok: Bool = msg_send![&*engine, startAndReturnError: std::ptr::null_mut::<Obj>()];
        if !ok.as_bool() {
            return None;
        }
        Some(Self {
            engine,
            node,
            format,
            rate,
            running: true,
            shared: borrowed,
        })
    }
    unsafe fn ensure_running(&mut self) -> bool {
        if self.running {
            let on: Bool = msg_send![&*self.engine, isRunning];
            if on.as_bool() {
                return true;
            }
        }
        let ok: Bool = msg_send![&*self.engine, startAndReturnError: std::ptr::null_mut::<Obj>()];
        self.running = ok.as_bool();
        self.running
    }
    unsafe fn schedule(
        &self,
        samples: &[f32],
        pending: &Arc<AtomicUsize>,
        cancel: &Arc<AtomicU64>,
        epoch: u64,
    ) -> bool {
        let alloc: Allocated<AnyObject> = msg_send![class!(AVAudioPCMBuffer), alloc];
        let buf: Option<Retained<AnyObject>> =
            msg_send![alloc, initWithPCMFormat:&*self.format, frameCapacity:samples.len() as u32];
        let Some(buf) = buf else {
            return false;
        };
        let _: () = msg_send![&*buf, setFrameLength:samples.len() as u32];
        let data: *const *mut f32 = msg_send![&*buf, floatChannelData];
        if data.is_null() || (*data).is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(samples.as_ptr(), *data, samples.len());
        let pending = pending.clone();
        let cancel = cancel.clone();
        let callback = RcBlock::new(move |_: isize| {
            if cancel.load(Ordering::Acquire) == epoch {
                let _ = pending.fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| {
                    Some(v.saturating_sub(1))
                });
            }
        });
        let _: () = msg_send![&*self.node,
            scheduleBuffer:&*buf
            completionCallbackType:2isize
            completionHandler:&*callback];
        true
    }
    unsafe fn halt(&mut self) {
        let _: () = msg_send![&*self.node, stop];
        if !self.shared {
            let _: () = msg_send![&*self.engine, stop];
        }
        self.running = false;
    }
}
// 豆包实时语音的下行 PCM 播放器：24kHz pcm_s16le 解码为 f32 后直接排队播放。
// 与 Reader 独立，打断时整体停掉并丢弃尚未播完的块。
pub(super) struct PcmPlayer {
    out: Option<AudioOut>,
    // 豆包全双工：下行播放复用麦克风输入的同一个 AVAudioEngine。此前输入 AEC
    // 引擎与独立播放引擎并存，第二个引擎启动时 CoreAudio 重整音频会话会让输入
    // tap 停摆（3 秒无帧，看门狗误判「未收到音频」直接拆掉会话）。单引擎全双工
    // 下，AEC 的回声参考还包含本端外放，回声消除才真正生效。
    shared: Option<Retained<AnyObject>>,
    pending: Arc<AtomicUsize>,
    cancel: Arc<AtomicU64>,
    epoch: u64,
    played: bool,
}
impl PcmPlayer {
    pub fn new() -> Self {
        Self {
            out: None,
            shared: None,
            pending: Arc::new(AtomicUsize::new(0)),
            cancel: Arc::new(AtomicU64::new(0)),
            epoch: 0,
            played: false,
        }
    }
    pub unsafe fn bind(&mut self, engine: Retained<AnyObject>) {
        self.stop();
        self.out = None;
        self.shared = Some(engine);
    }
    pub unsafe fn unbind(&mut self) {
        self.stop();
        self.out = None;
        self.shared = None;
    }
    pub fn busy(&self) -> bool {
        self.played || self.pending.load(Ordering::Acquire) > 0
    }
    pub unsafe fn push(&mut self, samples: &[f32], rate: i32) {
        if samples.is_empty() || rate <= 0 {
            return;
        }
        if self.out.as_ref().is_none_or(|o| o.rate != rate) {
            self.out = AudioOut::open(rate, self.shared.clone());
            self.played = false;
        }
        let Some(out) = self.out.as_ref() else { return };
        self.pending.fetch_add(1, Ordering::AcqRel);
        if !out.schedule(samples, &self.pending, &self.cancel, self.epoch) {
            self.pending.fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| {
                Some(v.saturating_sub(1))
            }).ok();
            self.played = false;
            return;
        }
        self.played = true;
        if let Some(out) = self.out.as_mut()
            && out.ensure_running()
        {
            let playing: Bool = msg_send![&*out.node, isPlaying];
            if !playing.as_bool() {
                let _: () = msg_send![&*out.node, play];
            }
        }
    }
    pub unsafe fn stop(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.cancel.store(self.epoch, Ordering::Release);
        self.pending.store(0, Ordering::Release);
        self.played = false;
        if let Some(out) = self.out.as_mut() {
            out.halt();
        }
        // 保留已建立的 AudioOut（格式固定 24k）：打断后引擎已停、不再占用设备，
        // 下一轮音频到达时直接复用，省去重建 AVAudioEngine 的延迟。
    }
    pub unsafe fn poll(&mut self) {
        if self.pending.load(Ordering::Acquire) == 0 {
            self.played = false;
        }
        if self.played {
            let paused = match self.out.as_ref() {
                Some(out) => {
                    let playing: Bool = msg_send![&*out.node, isPlaying];
                    !playing.as_bool()
                }
                None => false,
            };
            if paused
                && self.pending.load(Ordering::Acquire) > 0
                && let Some(out) = self.out.as_mut()
                && out.ensure_running()
            {
                let _: () = msg_send![&*out.node, play];
            }
        }
    }
}

pub(super) struct ReadingProgress {
    pub playing: bool,
    pub pending: usize,
    pub jobs: usize,
    pub underruns: usize,
    pub audio_secs: f64,
}
pub(super) struct Reader {
    speaker: Obj,
    epoch: u64,
    cancel: Arc<AtomicU64>,
    pool: Option<SynthPool>,
    msg_rx: Option<mpsc::Receiver<WorkerMsg>>,
    workers: usize,
    ready_ok: usize,
    ready_failures: usize,
    next_seq: u64,
    jobs: VecDeque<JobState>,
    out: Option<AudioOut>,
    pending_buffers: Arc<AtomicUsize>,
    playing: bool,
    buffered: f64,
    starved: bool,
    underruns: usize,
    audio_secs: f64,
    idle_since: Option<Instant>,
    fallback: bool,
    fallback_queue: VecDeque<String>,
}
impl Reader {
    pub unsafe fn new(speaker: Obj) -> Self {
        Self {
            speaker,
            epoch: 0,
            cancel: Arc::new(AtomicU64::new(0)),
            pool: None,
            msg_rx: None,
            workers: 0,
            ready_ok: 0,
            ready_failures: 0,
            next_seq: 1,
            jobs: VecDeque::new(),
            out: None,
            pending_buffers: Arc::new(AtomicUsize::new(0)),
            playing: false,
            buffered: 0.0,
            starved: false,
            underruns: 0,
            audio_secs: 0.0,
            idle_since: None,
            fallback: false,
            fallback_queue: VecDeque::new(),
        }
    }
    // Open the TTS engines in the background before the first sentence is
    // ready, so model loading overlaps with the model's own streaming reply.
    pub unsafe fn prewarm(&mut self) {
        if self.pool.is_some() || self.fallback {
            return;
        }
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let (msg_tx, msg_rx) = mpsc::channel::<WorkerMsg>();
        let shared = Arc::new(Mutex::new(job_rx));
        let mut workers = 0usize;
        for worker in 0..TTS_WORKERS {
            let shared = shared.clone();
            let tx = msg_tx.clone();
            let cancel = self.cancel.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("wali-tts-{worker}"))
                .spawn(move || {
                    let engine = tts::Engine::open().map(Arc::new);
                    if worker == 0 && engine.is_some() {
                        eprintln!("TTS: neural (MeloTTS zh-en)");
                    }
                    let _ = tx.send(WorkerMsg::Ready {
                        ok: engine.is_some(),
                        worker,
                    });
                    let Some(engine) = engine else { return };
                    let rate = engine.sample_rate();
                    loop {
                        let job = {
                            let rx = shared.lock().unwrap_or_else(|e| e.into_inner());
                            rx.recv()
                        };
                        let Ok(job) = job else { break };
                        if cancel.load(Ordering::Acquire) != job.epoch {
                            let _ = tx.send(WorkerMsg::Finished {
                                seq: job.seq,
                                epoch: job.epoch,
                            });
                            continue;
                        }
                        let _ = engine.speak(&job.text, tts::RATE, |pcm| {
                            if cancel.load(Ordering::Acquire) != job.epoch {
                                return false;
                            }
                            tx.send(WorkerMsg::Chunk {
                                seq: job.seq,
                                epoch: job.epoch,
                                rate,
                                samples: pcm.to_vec(),
                            })
                            .is_ok()
                        });
                        let _ = tx.send(WorkerMsg::Finished {
                            seq: job.seq,
                            epoch: job.epoch,
                        });
                    }
                });
            if spawned.is_ok() {
                workers += 1;
            }
        }
        if workers == 0 {
            self.enter_fallback();
            return;
        }
        self.workers = workers;
        self.pool = Some(SynthPool { tx: job_tx });
        self.msg_rx = Some(msg_rx);
    }
    // Block until the prewarmed engines finish loading (used by the synthetic
    // reading check; the interactive app lets this happen during startup).
    pub unsafe fn warm(&mut self) -> bool {
        self.prewarm();
        let start = Instant::now();
        while !self.fallback && self.ready_ok < self.workers && start.elapsed().as_secs() < 15 {
            if self.pool.is_none() {
                break;
            }
            self.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.ready_ok > 0 && !self.fallback
    }
    // Room for another sentence while keeping synthesis bounded ahead of play.
    pub fn wants_more(&self) -> bool {
        self.jobs.len() < MAX_SYNTH_JOBS
            && self.pending_buffers.load(Ordering::Acquire) < MAX_PENDING_BUFFERS
    }
    pub fn progress(&self) -> ReadingProgress {
        ReadingProgress {
            playing: self.playing,
            pending: self.pending_buffers.load(Ordering::Acquire),
            jobs: self.jobs.len(),
            underruns: self.underruns,
            audio_secs: self.audio_secs,
        }
    }
    unsafe fn enter_fallback(&mut self) {
        if self.fallback {
            return;
        }
        self.fallback = true;
        eprintln!("TTS: system voice");
        let pending: Vec<String> = self.jobs.drain(..).map(|j| j.text).collect();
        // Invalidate any in-flight neural job so its late chunks are ignored.
        self.epoch = self.epoch.wrapping_add(1);
        self.cancel.store(self.epoch, Ordering::Release);
        for text in pending {
            self.fallback_queue.push_back(text);
        }
        self.buffered = 0.0;
        self.playing = false;
        self.idle_since = None;
        self.pending_buffers.store(0, Ordering::Release);
        if let Some(out) = &mut self.out {
            out.halt();
        }
    }
    unsafe fn drive_fallback(&mut self) {
        loop {
            let speaking: Bool = msg_send![self.speaker, isSpeaking];
            if speaking.as_bool() {
                break;
            }
            let Some(next) = self.fallback_queue.pop_front() else {
                break;
            };
            let ok: Bool = msg_send![self.speaker, startSpeakingString:&*ns(&next)];
            if !ok.as_bool() {
                continue;
            }
            break;
        }
    }
    // Enqueue `part` for synthesis and playback. Returns false only when
    // nothing can speak it. Never blocks on synthesis or audio hardware.
    pub unsafe fn speak(&mut self, part: &str) -> bool {
        let text = part.trim();
        if text.is_empty() {
            return true;
        }
        if self.fallback {
            self.fallback_queue.push_back(text.to_owned());
            return true;
        }
        self.prewarm();
        if self.fallback {
            self.fallback_queue.push_back(text.to_owned());
            return true;
        }
        if self.pool.is_none() {
            self.enter_fallback();
            self.fallback_queue.push_back(text.to_owned());
            return true;
        }
        // A fresh burst starts from a stopped node so the prebuffer threshold
        // applies to the first words instead of leaking them out immediately.
        if self.jobs.is_empty()
            && self.pending_buffers.load(Ordering::Acquire) == 0
            && self.playing
        {
            self.playing = false;
            self.buffered = 0.0;
            if let Some(out) = &mut self.out {
                out.halt();
            }
        }
        let seq = self.next_seq;
        let sent = self
            .pool
            .as_ref()
            .is_some_and(|p| {
                p.tx.send(Job {
                    seq,
                    epoch: self.epoch,
                    text: text.to_owned(),
                })
                .is_ok()
            });
        if !sent {
            self.enter_fallback();
            self.fallback_queue.push_back(text.to_owned());
            return true;
        }
        self.next_seq += 1;
        self.jobs.push_back(JobState {
            seq,
            text: text.to_owned(),
            done: false,
            queued: Vec::new(),
        });
        self.idle_since = None;
        true
    }
    // Drain worker events, schedule audio and maintain playback state.
    pub unsafe fn poll(&mut self) {
        let mut msgs = Vec::new();
        if let Some(rx) = &self.msg_rx {
            for _ in 0..512 {
                match rx.try_recv() {
                    Ok(m) => msgs.push(m),
                    Err(_) => break,
                }
            }
        }
        for msg in msgs {
            self.on_message(msg);
        }
        if self.fallback {
            self.drive_fallback();
        }
        let pending = self.pending_buffers.load(Ordering::Acquire);
        if self.playing && !self.fallback {
            if pending == 0 && !self.jobs.is_empty() {
                if !self.starved {
                    self.starved = true;
                    self.underruns += 1;
                }
            } else if pending > 0 {
                self.starved = false;
            }
        }
        self.maybe_start();
        if self.playing && self.jobs.is_empty() && self.pending_buffers.load(Ordering::Acquire) == 0
        {
            self.playing = false;
            self.buffered = 0.0;
            self.starved = false;
            if let Some(out) = &mut self.out {
                out.halt();
            }
        }
        let pending = self.pending_buffers.load(Ordering::Acquire);
        if pending == 0 {
            self.idle_since = None;
        } else if !self.playing && !self.fallback && self.jobs.is_empty() {
            match self.idle_since {
                None => self.idle_since = Some(Instant::now()),
                Some(since) if since.elapsed().as_millis() >= IDLE_START_MS => {
                    if let Some(out) = &mut self.out {
                        if out.ensure_running() {
                            let _: () = msg_send![&*out.node, play];
                            self.playing = true;
                            self.buffered = 0.0;
                            self.idle_since = None;
                        }
                    }
                }
                Some(_) => {}
            }
        }
    }
    unsafe fn on_message(&mut self, msg: WorkerMsg) {
        match msg {
            WorkerMsg::Ready { ok, .. } => {
                if ok {
                    self.ready_ok += 1;
                } else {
                    self.ready_failures += 1;
                    if !self.fallback && self.ready_failures >= self.workers {
                        self.enter_fallback();
                    }
                }
            }
            WorkerMsg::Chunk {
                seq,
                epoch,
                rate,
                samples,
            } => {
                if epoch != self.epoch {
                    return;
                }
                let Some(pos) = self.jobs.iter().position(|j| j.seq == seq) else {
                    return;
                };
                if pos == 0 {
                    self.schedule_chunk(samples, rate);
                } else if let Some(job) = self.jobs.get_mut(pos) {
                    job.queued.push((samples, rate));
                }
            }
            WorkerMsg::Finished { seq, epoch } => {
                if epoch != self.epoch {
                    return;
                }
                let Some(pos) = self.jobs.iter().position(|j| j.seq == seq) else {
                    return;
                };
                self.jobs[pos].done = true;
                self.drain_finished();
            }
        }
    }
    // Chunks of later sentences wait in their slot until every earlier
    // sentence has been handed to the player, keeping spoken order exact.
    unsafe fn drain_finished(&mut self) {
        loop {
            let Some(front) = self.jobs.front_mut() else {
                break;
            };
            if front.queued.is_empty() && !front.done {
                break;
            }
            let chunks = std::mem::take(&mut front.queued);
            let done = front.done;
            for (samples, rate) in chunks {
                self.schedule_chunk(samples, rate);
            }
            if done {
                self.jobs.pop_front();
            } else {
                break;
            }
        }
    }
    unsafe fn schedule_chunk(&mut self, samples: Vec<f32>, rate: i32) {
        if samples.is_empty() || rate <= 0 || self.fallback {
            return;
        }
        if self.out.as_ref().is_none_or(|o| o.rate != rate) {
            self.out = AudioOut::open(rate, None);
            if self.out.is_none() {
                self.enter_fallback();
                return;
            }
        }
        let Some(out) = &self.out else { return };
        let secs = samples.len() as f64 / rate as f64;
        self.pending_buffers.fetch_add(1, Ordering::AcqRel);
        if !out.schedule(
            &samples,
            &self.pending_buffers,
            &self.cancel,
            self.epoch,
        ) {
            self.pending_buffers
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| {
                    Some(v.saturating_sub(1))
                })
                .ok();
            self.enter_fallback();
            return;
        }
        self.audio_secs += secs;
        if !self.playing {
            self.buffered += secs;
        }
    }
    unsafe fn maybe_start(&mut self) {
        if self.playing || self.fallback {
            return;
        }
        if self.pending_buffers.load(Ordering::Acquire) == 0
            || self.buffered < PREBUFFER_SECS
        {
            return;
        }
        let Some(out) = &mut self.out else { return };
        if out.ensure_running() {
            let _: () = msg_send![&*out.node, play];
            self.playing = true;
            self.buffered = 0.0;
            self.idle_since = None;
        }
    }
    // Returns true while a reply is still being synthesized or played.
    pub unsafe fn busy(&mut self) -> bool {
        self.poll();
        if self.fallback {
            self.drive_fallback();
            let speaking: Bool = msg_send![self.speaker, isSpeaking];
            return !self.fallback_queue.is_empty() || speaking.as_bool();
        }
        !self.jobs.is_empty() || self.pending_buffers.load(Ordering::Acquire) > 0
    }
    pub unsafe fn stop(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.cancel.store(self.epoch, Ordering::Release);
        self.jobs.clear();
        self.fallback_queue.clear();
        self.buffered = 0.0;
        self.playing = false;
        self.starved = false;
        self.idle_since = None;
        self.pending_buffers.store(0, Ordering::Release);
        if let Some(out) = &mut self.out {
            out.halt();
        }
        let _: () = msg_send![self.speaker, stopSpeaking];
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        unsafe { self.stop() };
    }
}
// Synthetic-only check: no microphone, no screen access. Splits a reply the
// way the chat does, streams it through the real neural voice and measures
// time to first sound, total audio, gaps and starvation.
pub(super) unsafe fn check_reading() {
    let speaker: Retained<AnyObject> = msg_send![class!(NSSpeechSynthesizer), new];
    let speaker = Retained::into_raw(speaker);
    let mut reader = Reader::new(speaker);
    let reply = "你好！我是 WaLi 的即时对话助手，可以：\n• 日常问答、解释概念、写作、翻译、总结、头脑风暴\n• 陪你讨论问题、帮你整理思路\n• 在你直接描述指令后，操作桌面应用；是否完成以本机回执为准\n\n目前没有正在执行的任务。之前有几项未完成或被中断的事项（打开计算器算 1+1、做英语讲解 PPT、打断朗读核验等），需要继续的话直接告诉我具体指令即可。";
    let mut playback = crate::dialogue::Playback::default();
    playback.feed(reply, true);
    let parts: Vec<String> = std::iter::from_fn(|| playback.next()).collect();
    assert!(parts.len() >= 6, "断句过少: {}", parts.len());
    let warm_start = Instant::now();
    assert!(reader.warm(), "TTS 引擎不可用");
    println!("TTS 引擎预热 {} ms", warm_start.elapsed().as_millis());
    let start = Instant::now();
    for part in &parts {
        assert!(reader.speak(part), "无法开始朗读");
    }
    let mut first_audio_ms: Option<u128> = None;
    let mut ended = false;
    while start.elapsed().as_secs() < 90 {
        let p = reader.progress();
        if p.playing && first_audio_ms.is_none() {
            first_audio_ms = Some(start.elapsed().as_millis());
        }
        if !reader.busy() {
            ended = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(ended, "朗读超时");
    let elapsed = start.elapsed().as_secs_f64();
    let p = reader.progress();
    let first_ms = first_audio_ms.expect("没有开始播放");
    let gaps_ms = ((elapsed - first_ms as f64 / 1000.0 - p.audio_secs) * 1000.0).max(0.0);
    for part in &parts {
        println!("  · {part}");
    }
    println!(
        "断句 {} 段；首音 {} ms；音频 {:.2}s；总时长 {:.2}s；间断 {:.0} ms；欠载 {} 次",
        parts.len(),
        first_ms,
        p.audio_secs,
        elapsed,
        gaps_ms,
        p.underruns
    );
    assert!(first_ms < 3000, "首音过慢: {first_ms} ms");
    assert!(
        gaps_ms < 900.0,
        "朗读间断过长: {gaps_ms:.0} ms（欠载 {} 次）",
        p.underruns
    );
    println!(
        "连续朗读验证通过：断句 {} 段 · 首音 {} ms · 音频 {:.2}s · 总时长 {:.2}s · 间断 {:.0} ms",
        parts.len(),
        first_ms,
        p.audio_secs,
        elapsed,
        gaps_ms
    );
}
// Voice barge-in only applies when echo-processed listening is live during
// playback, the microphone is on, and the chat is not waiting for a wake word
// (a running desktop task requires the invocation or an explicit stop).
fn barge_in_ready(
    live: bool,
    mic_on: bool,
    playing: bool,
    requires_invocation: bool,
    gate_speaking: bool,
) -> bool {
    live && mic_on && playing && !requires_invocation && gate_speaking
}
impl App {
    pub(super) unsafe fn input_tick(&mut self) {
        let Some(v) = &mut self.voice else { return };
        let (frames, peak, rms) = v.meter.take();
        v.volume = (peak as f64 * 8.).min(1.);
        if frames > 0 {
            v.last_frame = Instant::now();
            v.revived = false;
            if rms >= 0.0015 || peak >= 0.012 {
                v.last_audio = Some(v.last_frame);
                v.heard = true;
            }
        }
        if v.last_frame.elapsed().as_secs() >= 3 {
            // 豆包全双工：音频会话重整（外放开启/设备切换）可让输入 tap 暂时
            // 停摆。先尝试重启输入引擎一次，恢复帧则继续会话，仍无帧才判定
            // 麦克风故障，避免招呼语播放期间误杀整个语音会话。
            if v.is_doubao() && !v.revived && v.revive_input() {
                v.revived = true;
                return;
            }
            self.speech_failure("未收到音频 · 请检查输入设备并重新开麦");
            return;
        }
        if v.is_doubao() {
            return;
        }
        if !v.ready
            || self.attention.awaiting_invocation()
            || self.session.busy
            || self.conversation.session.busy
            || self.job.is_some()
            || self.suspended.is_some()
            || self.resume_voice.is_some()
            || self.utterance.is_some()
            || self.query.is_some()
        {
            return;
        }
        let hint = match v.last_audio.map(|t| t.elapsed().as_millis()) {
            Some(0..=600) => "收到声音 · 正在识别…",
            Some(601..=1800) => "正在识别…",
            Some(_) if !v.hint.is_empty() && self.last_input.elapsed().as_secs() >= 2 => {
                "未听清 · 请再说一次"
            }
            None if !v.heard && self.last_input.elapsed().as_secs() >= 4 => {
                "未检测到声音 · 请检查麦克风输入"
            }
            _ => return,
        };
        if v.hint != hint {
            v.hint = hint;
            set(self.status, hint);
        }
    }
    unsafe fn write_preview(&self, s: &str) {
        set(self.entry, s);
        let editor: Obj = msg_send![self.entry, currentEditor];
        if !editor.is_null() {
            let _: () = msg_send![editor,moveToEndOfDocument:NIL];
        }
    }
    pub(super) unsafe fn show_transcript(&mut self, spoken: String, done: bool) {
        let current = text(self.entry);
        let inline = self
            .utterance
            .as_ref()
            .map(|d| d.inline)
            .unwrap_or(current.is_empty());
        if let Some(previous) = &self.utterance
            && previous.inline
            && current != previous.text
        {
            // Manual edits supersede recognition, including a late final.
            self.utterance = None;
            self.speech_failure("已保留编辑内容 · 请按回车发送");
            return;
        }
        if inline {
            self.write_preview(&spoken);
            set(
                self.status,
                if self.job.is_some() || self.suspended.is_some() {
                    "正在听写 · 当前任务继续执行"
                } else if self.session.busy {
                    "正在听写 · 当前回复继续"
                } else {
                    "正在听写 · 停顿后发送"
                },
            );
        } else {
            set(self.status, &spoken);
        }
        self.utterance = Some(Draft {
            text: spoken,
            inline,
            changed: Instant::now(),
        });
        self.final_utterance = done;
    }
    pub(super) unsafe fn stopped_draft(&mut self, options: &[String]) {
        let draft = self.resolve_speech(options);
        if !draft.is_empty() && text(self.entry).is_empty() {
            self.write_preview(&draft);
            set(self.status, "已保留听写 · 回车发送");
        }
    }
    pub(super) fn accept_short_reply(&self, spoken: &str) -> bool {
        // Short numbers can answer a follow-up or supply a task parameter.
        let s = spoken.trim_matches(|c: char| c.is_whitespace() || "，。！？、,.!?".contains(c));
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_digit() || "零〇一二两三四五六七八九十".contains(c))
            && self.mic_on
            && (self.job.as_ref().is_some_and(|job| job.agent)
                || (self.last_reply.is_some() && self.last_input.elapsed().as_secs() < 180))
    }
    pub(super) unsafe fn commit_transcript(&mut self) {
        if self
            .utterance
            .as_ref()
            .is_some_and(|d| speech_fragment(&d.text) && !self.accept_short_reply(&d.text))
        {
            self.discard_fragment();
            return;
        }
        let Some(draft) = self.utterance.take() else {
            return;
        };
        self.final_utterance = false;
        if draft.inline {
            if text(self.entry) != draft.text {
                self.speech_failure("已保留编辑内容 · 请按回车发送");
                return;
            }
            self.write_preview("");
        }
        if let Some(v) = &mut self.voice {
            v.last_audio = None;
            v.hint = "";
        }
        self.submit(draft.text);
        self.resume_mic();
    }

    pub(super) unsafe fn discard_fragment(&mut self) {
        if let Some(draft) = self.utterance.take()
            && draft.inline
            && text(self.entry) == draft.text
        {
            self.write_preview("");
        }
        if let Some(v) = &mut self.voice {
            v.last_audio = None;
            v.hint = "";
        }
        self.final_utterance = false;
        self.resume_mic();
        if self.job.is_none() && !self.session.busy && self.suspended.is_none() {
            set(self.status, "未听到完整指令 · 请继续说");
        }
    }

    // Filler/backchannel recognized as final: drop any draft without
    // submitting, keep the task running, and keep listening.
    pub(super) unsafe fn discard_noise(&mut self, status: &str) {
        if let Some(draft) = self.utterance.take()
            && draft.inline
            && text(self.entry) == draft.text
        {
            self.write_preview("");
        }
        if let Some(v) = &mut self.voice {
            v.last_audio = None;
            v.hint = "";
        }
        self.final_utterance = false;
        if self.job.is_none()
            && !self.session.busy
            && !self.conversation.session.busy
            && self.resume_voice.is_none()
        {
            set(self.status, status);
        }
        if self.mic_on {
            self.resume_mic();
        }
    }

    pub(super) unsafe fn resolve_speech(&self, options: &[String]) -> String {
        let mut targets = Vec::new();
        if options.len() > 1 {
            if self.demo.active {
                for item in [self.demo.button, self.demo.check] {
                    let label: *const NSString = msg_send![item, title];
                    targets.push((*label).to_string());
                }
            } else if let Some((pid, label)) = &self.last_label
                && *pid == self.pid
            {
                targets.push(label.clone());
            }
        }
        let transcript = choose(
            options,
            &targets.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        crate::navigation::spoken_app_name(transcript).into_owned()
    }

    pub(super) unsafe fn speech_failure(&mut self, reason: &str) {
        self.attention.reset();
        self.mic += 1;
        self.doubao_reset();
        self.voice = None;
        self.mic_on = false;
        self.restart_after_read = false;
        self.save_unfinished();
        set(self.status, reason);
    }
    pub(super) unsafe fn save_unfinished(&mut self) {
        self.final_utterance = false;
        if let Some(draft) = self.utterance.take()
            && !draft.inline
        {
            if text(self.entry).is_empty() {
                self.write_preview(&draft.text)
            } else {
                self.add("听写草稿 · 未发送", &draft.text)
            }
        }
    }
    pub(super) unsafe fn listening(&mut self) {
        if let Some(v) = &mut self.voice {
            v.ready = true;
        }
        if self.voice.as_ref().is_some_and(|v| v.is_doubao()) {
            set(
                self.status,
                if self.doubao_ready {
                    "豆包实时语音已连接 · 直接说话即可"
                } else {
                    "豆包实时语音连接中…"
                },
            );
            return;
        }
        if self.job.is_some()
            || self.suspended.is_some()
            || self.utterance.is_some()
            || self.session.busy
            || self.conversation.session.busy
        {
            return;
        }
        if let Some(v) = &self.voice {
            set(
                self.status,
                if self.duplex_requested() && !v.processed {
                    "回声处理不可用 · 改为轮流听说"
                } else if v.offline() {
                    "本地听写 · 请说话"
                } else {
                    "正在听 · 停顿后发送文字"
                },
            );
        }
    }
    pub(super) unsafe fn duplex_requested(&self) -> bool {
        self.settings.speak_enabled && self.settings.duplex_enabled
    }
    pub(super) unsafe fn resume_mic(&mut self) {
        self.attention.end_utterance();
        if !self.mic_on {
            return;
        }
        // 豆包全双工会话一次连接持续多轮，不需要像本地听写那样重建识别器。
        if self.doubao_live() {
            return;
        }
        self.mic += 1;
        self.final_utterance = false;
        if let Some(v) = &mut self.voice {
            v.renew(self.tx.clone(), self.mic)
        } else if !self.headless {
            authorize(self.tx.clone(), self.mic);
        }
    }

    pub(super) unsafe fn playback_tick(&mut self) {
        // An energy spike is not evidence of addressing the assistant. Only
        // accepted speech, the interruption button or shortcut stops playback.
        if let Some(voice) = &self.voice {
            voice.onset.store(false, Ordering::Release);
        }
        self.reader.poll();
        let live = self.voice.as_ref().is_some_and(|l| l.processed);
        let requires_invocation = self.job.is_some()
            || self.suspended.is_some()
            || self.attention.awaiting_invocation();
        let playing = self.resume_voice.is_some() || self.playback.has_pending();
        let gate_speaking = self
            .voice
            .as_ref()
            .is_some_and(|l| l.gate.as_ref().is_some_and(|g| g.speaking()));
        // Checked on every tick while audio is playing, not only while new
        // sentences are being prefetched: once every sentence has been handed
        // to the synthesizer this is the only point that hears a barge-in.
        if barge_in_ready(
            live,
            self.mic_on,
            playing,
            requires_invocation,
            gate_speaking,
        ) {
            // The user started speaking during playback. Stop the current
            // reply at once and keep listening so the new speech becomes the
            // next input; no shortcut is needed.
            self.interrupt_playback();
            set(self.status, "已听到插话 · 停止朗读");
            return;
        }
        // Hand queued sentences to the synthesizer ahead of playback so the
        // next sentence renders while the current one is still being spoken.
        while self.reader.wants_more() {
            let Some(part) = self.playback.next() else {
                break;
            };
            if self.mic_on && !live && self.voice.is_some() {
                if self.utterance.is_some() {
                    // Never drop the microphone mid-utterance to read aloud:
                    // that stranded the recognized draft and left it unexecuted.
                    // Treat it as barge-in: stop this spoken reply, keep listening.
                    self.interrupt_playback();
                    return;
                }
                self.mic += 1;
                self.restart_after_read = true;
                self.voice = None;
            }
            let ok = self.reader.speak(&part);
            self.resume_voice = Some(Instant::now());
            if !ok {
                return set(self.status, "朗读不可用");
            }
            if self.mic_on {
                set(
                    self.status,
                    if live && requires_invocation {
                        "边听边读 · 可直接说新指令或按 Cmd+D 打断"
                    } else if live {
                        "边听边读 · 可直接插话或输入新内容打断"
                    } else {
                        "朗读中 · 输入新内容或按 Cmd+D 打断"
                    },
                );
            }
        }
        if let Some(start) = self.resume_voice {
            if start.elapsed().as_millis() < 180 {
                return;
            }
            if self.reader.busy() {
                return;
            }
            self.resume_voice = None;
            if self.mic_on {
                self.attention.refresh(self.attention_clock.elapsed());
                self.last_input = Instant::now();
            }
            self.echo_tail = Some(Instant::now());
            if self.voice.is_some()
                && !self.session.busy
                && !self.conversation.session.busy
                && self.job.is_none()
            {
                set(
                    self.status,
                    if self.attention.awaiting_invocation() {
                        "正在听 · 可以继续说"
                    } else {
                        "正在听 · 可以继续提问"
                    },
                );
            }
        }
        // The queue is drained: if the last sentence has finished reading the
        // answering side is done with this reply.
        if !self.reader.busy() && !self.playback.has_pending() {
            if self.duplex.active_reply().is_some() && self.resume_voice.is_none() {
                self.duplex.reply_done();
            }
            if !self.session.busy
                && !self.conversation.session.busy
                && self.mic_on
                && self.voice.is_none()
                && self.restart_after_read
            {
                self.restart_after_read = false;
                self.resume_mic();
            }
        }
    }
}
// The tap supplies a non-interleaved AVAudioPCMBuffer owned by AVAudioEngine.
unsafe fn channel(pcm: &AnyObject) -> &[f32] {
    let n: u32 = msg_send![pcm, frameLength];
    let data: *const *const f32 = msg_send![pcm, floatChannelData];
    if n == 0 || data.is_null() || (*data).is_null() {
        return &[];
    }
    std::slice::from_raw_parts(*data, n as usize)
}
pub(super) unsafe fn smoke_pcm() {
    let fmt: Allocated<AnyObject> = msg_send![class!(AVAudioFormat), alloc];
    let fmt: Retained<AnyObject> =
        msg_send![fmt,initStandardFormatWithSampleRate:48000f64,channels:1u32];
    let pcm: Allocated<AnyObject> = msg_send![class!(AVAudioPCMBuffer), alloc];
    let pcm: Retained<AnyObject> = msg_send![pcm,initWithPCMFormat:&*fmt,frameCapacity:480u32];
    let _: () = msg_send![&*pcm,setFrameLength:480u32];
    let data: *const *mut f32 = msg_send![&*pcm, floatChannelData];
    assert!(!data.is_null() && !(*data).is_null());

    let mut detector = crate::onset::Onset::default();
    for i in 0..24 {
        for j in 0..480 {
            (*data).add(j).write(if i < 12 {
                0.
            } else {
                0.15 * (j as f32 * 0.1).sin()
            })
        }
        assert_eq!(detector.feed(channel(&pcm), 48000.), i == 15)
    }
    println!("synthetic AVAudioPCMBuffer onset verified");
}

// Drive the real streaming worker with a known 48 kHz mono float fixture. Only
// the expected practice command may enter the app, never arbitrary file content.
pub(super) unsafe fn check_fixture(a: &mut App, path: &str) {
    use std::time::Duration;
    let raw = std::fs::read(path).unwrap();
    let pcm: Vec<_> = raw
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    let (tx, rx) = UiSender::channel();
    let mut stream = offline::Stream::start(tx, a.mic, 48000.).unwrap();
    let start = Instant::now();
    assert!(
        matches!(
            rx.recv_timeout(Duration::from_secs(15)),
            Ok(Event::Listening(_))
        ),
        "offline model unavailable"
    );
    println!("offline model ready in {} ms", start.elapsed().as_millis());
    a.headless = true;
    a.demo.active = true;
    a.settings.speak_enabled = false;
    let fmt: Allocated<AnyObject> = msg_send![class!(AVAudioFormat), alloc];
    let fmt: Retained<AnyObject> =
        msg_send![fmt,initStandardFormatWithSampleRate:48000f64,channels:1u32];
    let kind: usize = msg_send![&*fmt, commonFormat];
    assert_eq!(kind, 1);
    let buffer: Allocated<AnyObject> = msg_send![class!(AVAudioPCMBuffer), alloc];
    let buffer: Retained<AnyObject> =
        msg_send![buffer,initWithPCMFormat:&*fmt,frameCapacity:1024u32];
    let data: *const *mut f32 = msg_send![&*buffer, floatChannelData];
    let send = |stream: &offline::Stream, samples: &[f32]| {
        let _: () = msg_send![&*buffer,setFrameLength:samples.len() as u32];
        std::ptr::copy_nonoverlapping(samples.as_ptr(), *data, samples.len());
        stream.push(channel(&buffer));
        std::thread::sleep(Duration::from_millis(3));
    };
    for _ in 0..285 {
        send(&stream, &[0.; 1024]);
    }
    assert!(rx.try_recv().is_err(), "silence caused a speech event");
    for turn in 1..=2 {
        set(a.demo.result, "");
        let begin = Instant::now();
        stream.id = a.mic;
        for _ in 0..10 {
            send(&stream, &[0.; 1024]);
        }
        for samples in pcm.chunks(1024) {
            send(&stream, samples)
        }
        for _ in 0..95 {
            send(&stream, &[0.; 1024]);
        }
        loop {
            match rx
                .recv_timeout(Duration::from_secs(4))
                .expect("no endpoint")
            {
                Event::Speech(id, text, done) if id == a.mic => {
                    if done {
                        assert_eq!(a.resolve_speech(&text), "点击预览");
                    }
                    a.tx.send(Event::Speech(id, text, done)).unwrap();
                    a.tick();
                    if done {
                        break;
                    }
                    assert!(a.job.is_none() && !super::text(a.entry).is_empty());
                }
                Event::SpeechError(_, e) => panic!("{e}"),
                _ => {}
            }
        }
        while a.job.is_some() && begin.elapsed().as_secs() < 6 {
            a.tick();
            let enabled: Bool = msg_send![a.confirm, isEnabled];
            assert!(!enabled.as_bool(), "actions must never wait for a click");
            std::thread::sleep(Duration::from_millis(3))
        }
        assert!(a.job.is_none());
        assert!(text(a.status).contains("点击「预览」"));
        assert_eq!(text(a.demo.result), "预览完成");
        println!("turn {turn}: synthetic PCM -> 点击预览 -> executed directly -> 预览完成");
        a.stop();
    }
    stream.id = a.mic;
    for samples in pcm.chunks(1024) {
        send(&stream, samples);
    }
    stream.finish();
    a.mic += 1;
    loop {
        if let Event::StoppedDraft(id, options) = rx.recv_timeout(Duration::from_secs(3)).unwrap() {
            a.tx.send(Event::StoppedDraft(id, options)).unwrap();
            a.tick();
            assert_eq!(text(a.entry), "点击预览");
            assert!(a.job.is_none() && !a.session.busy);
            println!("manual mic-off drains to editable draft without executing");
            break;
        }
    }
}

// The only allowed final command in this opt-in integration test is the app
// chosen by the fixed test flag. No other transcript reaches submit().
pub(super) unsafe fn check_spoken_open(a: &mut App, path: &str, expected: &str) {
    use std::time::Duration;
    let bytes = std::fs::read(path).unwrap();
    let samples = bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect::<Vec<_>>();
    let (tx, rx) = UiSender::channel();
    let stream = offline::Stream::start(tx, a.mic, 48000.).unwrap();
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(10)),
        Ok(Event::Listening(_))
    ));
    let peak = samples.iter().map(|v| v.abs()).fold(0., f32::max);
    let pcm = samples.iter().map(|v| v * 0.126 / peak).collect::<Vec<_>>();
    let mut visible = false;
    let mut done = false;
    for packet in std::iter::repeat_n(&[0.; 4800][..], 3)
        .chain(pcm.chunks(4800))
        .chain(std::iter::repeat_n(&[0.; 4800][..], 30))
    {
        stream.push(packet);
        std::thread::sleep(Duration::from_millis(100));
        while let Ok(event) = rx.try_recv() {
            if let Event::Speech(id, words, finalized) = event {
                if finalized {
                    let transcript = a.resolve_speech(&words);
                    let plan = crate::task::Plan::local(&transcript).unwrap();
                    assert_eq!(plan.last().op, crate::task::Op::Open);
                    assert_eq!(
                        crate::navigation::app_query(&plan.last().label).as_deref(),
                        Some(expected)
                    );
                    assert!(matches!(
                        crate::navigation::route(&transcript),
                        crate::navigation::Route::Sequence
                    ));
                    assert_eq!(plan.summary(), plan.last().describe());
                }
                a.tx.send(Event::Speech(id, words, finalized)).unwrap();
                a.tick();
                if finalized {
                    done = true;
                    break;
                }
                assert!(!text(a.entry).is_empty() && a.job.is_none());
                visible = true;
            }
        }
        if done {
            break;
        }
    }
    assert!(visible && done);
    println!("48 kHz synthetic {expected}: inline partial visible, local launch routed");
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn noise_fragments_stay_out_of_auto_submit() {
        for fragment in ["  五。", "5", "嗯嗯", "啊！", "一二三", "车"] {
            assert!(speech_fragment(fragment));
        }
        for complete in [
            "好",
            "停",
            "停止",
            "天津",
            "五点提醒我",
            "打开谷歌浏览器使用百度搜索",
            "你好",
        ] {
            assert!(!speech_fragment(complete));
        }
    }
    #[test]
    fn quiet_offline_draft_eventually_commits() {
        assert!(!draft_timed_out(true, 1300));
        assert!(draft_timed_out(true, 1301));
        assert!(draft_timed_out(true, 2000));
        // System dictation keeps its shorter 650 ms partial timeout.
        assert!(!draft_timed_out(false, 650));
        assert!(draft_timed_out(false, 651));
    }
    #[test]
    fn only_rerank_matching_commands() {
        for (top, second, expected) in [
            ("点击玉兰", "点击预览", "点击预览"),
            ("点击玉兰", "定位预览", "点击玉兰"),
            ("不要点击玉兰", "点击预览", "不要点击玉兰"),
            ("点击它", "点击预览", "点击它"),
            ("玉兰", "点击预览", "玉兰"),
            ("点击玉兰然后等待", "点击预览", "点击玉兰然后等待"),
        ] {
            let options = [top.to_string(), second.to_string()];
            assert_eq!(choose(&options, &["预览"]), expected);
            assert_eq!(choose(&options, &[]), top);
        }
        assert!(apple_error("kAFAssistantErrorDomain", 1101).contains("连接失效"));
    }
    #[test]
    fn barge_in_needs_live_playback_and_open_chat() {
        assert!(barge_in_ready(true, true, true, false, true));
        assert!(!barge_in_ready(false, true, true, false, true));
        assert!(!barge_in_ready(true, false, true, false, true));
        assert!(!barge_in_ready(true, true, false, false, true));
        assert!(!barge_in_ready(true, true, true, true, true));
        assert!(!barge_in_ready(true, true, true, false, false));
    }
}
