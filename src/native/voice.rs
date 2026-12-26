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
    onset: Arc<AtomicBool>,
    gate: Option<vad::Gate>,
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
        self.apple.is_none()
    }
    pub fn level(&self) -> f64 {
        self.volume
    }
    pub unsafe fn renew(&mut self, tx: UiSender, id: u64) {
        let mut s = self.sink.lock().unwrap();
        s.onset = crate::onset::Onset::default();
        self.onset.store(false, Ordering::Release);
        if let Some(gate) = &self.gate {
            gate.reset();
        }
        match &mut s.destination {
            Destination::Offline(stream) => stream.id = id,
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
        onset,
        gate,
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
// The spoken-reply output path. Neural generation (MeloTTS via sherpa-onnx)
// runs off-thread and the finished waveform is promoted to an AVAudioPlayer
// on the main thread; the system synthesizer remains the fallback when the
// model is missing. `speak` never blocks the main thread.
use std::{ffi::CString, sync::mpsc, sync::OnceLock};
pub(super) struct Reader {
    speaker: Obj,
    engine: OnceLock<Option<Arc<tts::Engine>>>,
    player: Option<Retained<AnyObject>>,
    chunks: Option<mpsc::Receiver<Vec<u8>>>,
    cancel: Arc<AtomicBool>,
}
impl Reader {
    pub unsafe fn new(speaker: Obj) -> Self {
        Self {
            speaker,
            engine: OnceLock::new(),
            player: None,
            chunks: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
    // Returns true while a reply is being synthesized or played. Finished
    // generations are promoted to the player here.
    pub unsafe fn busy(&mut self) -> bool {
        if let Some(rx) = &self.chunks {
            match rx.try_recv() {
                Ok(data) => {
                    self.chunks = None;
                    let bytes: Obj = msg_send![class!(NSData),
                        dataWithBytes: data.as_ptr(), length: data.len()];
                    let alloc: Allocated<AnyObject> = msg_send![class!(AVAudioPlayer), alloc];
                    let player: Option<Retained<AnyObject>> = msg_send![alloc,
                        initWithData: &*bytes, error: std::ptr::null_mut::<Obj>()];
                    if let Some(player) = player {
                        let ok: Bool = msg_send![&player, play];
                        if ok.as_bool() {
                            self.player = Some(player);
                            return true;
                        }
                        return false;
                    }
                    return false;
                }
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => self.chunks = None,
            }
        }
        if let Some(player) = &self.player {
            let playing: Bool = msg_send![player, isPlaying];
            if playing.as_bool() {
                return true;
            }
            self.player = None;
        }
        let speaking: Bool = msg_send![self.speaker, isSpeaking];
        speaking.as_bool()
    }
    // Start rendering `part`. Returns false only when nothing can speak it.
    pub unsafe fn speak(&mut self, part: &str) -> bool {
        self.cancel.store(false, Ordering::Release);
        self.player = None;
        let engine = self.engine.get_or_init(|| {
            let opened = tts::Engine::open().map(Arc::new);
            eprintln!(
                "TTS: {}",
                if opened.is_some() {
                    "neural (MeloTTS zh-en)"
                } else {
                    "system voice"
                }
            );
            opened
        });
        let Some(engine) = engine else {
            let ok: Bool = msg_send![self.speaker, startSpeakingString:&*ns(part)];
            return ok.as_bool();
        };
        let Ok(text) = CString::new(part) else {
            return false;
        };
        let text = text.to_str().expect("CString 来自 &str").to_owned();
        let (tx, rx) = mpsc::channel();
        let cancel = self.cancel.clone();
        let engine = engine.clone();
        let spawned = std::thread::Builder::new()
            .name("wali-tts".into())
            .spawn(move || {
                let rate = engine.sample_rate();
                let mut buf: Vec<f32> = Vec::new();
                let mut aborted = false;
                engine.speak(&text, tts::RATE, |pcm| {
                    if cancel.load(Ordering::Relaxed) {
                        aborted = true;
                        return false;
                    }
                    buf.extend_from_slice(pcm);
                    true
                });
                if !aborted && !buf.is_empty() {
                    let _ = tx.send(tts::wav(&buf, rate));
                }
            });
        if spawned.is_err() {
            return false;
        }
        self.chunks = Some(rx);
        true
    }
    pub unsafe fn stop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.chunks = None;
        if let Some(player) = &self.player {
            let _: () = msg_send![player, stop];
        }
        self.player = None;
        let _: () = msg_send![self.speaker, stopSpeaking];
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        unsafe { self.stop() };
    }
}
impl App {
    pub(super) unsafe fn input_tick(&mut self) {
        let Some(v) = &mut self.voice else { return };
        let (frames, peak, rms) = v.meter.take();
        v.volume = (peak as f64 * 8.).min(1.);
        if frames > 0 {
            v.last_frame = Instant::now();
            if rms >= 0.0015 || peak >= 0.012 {
                v.last_audio = Some(v.last_frame);
                v.heard = true;
            }
        }
        if v.last_frame.elapsed().as_secs() >= 3 {
            self.speech_failure("未收到音频 · 请检查输入设备并重新开麦");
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
        self.reader.busy();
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
                        "正在听 · 请以「瓦力」开头继续"
                    } else {
                        "正在听 · 可以继续提问"
                    },
                )
            }
        }
        if let Some(part) = self.playback.next() {
            let live = self.voice.as_ref().is_some_and(|l| l.processed);
            let requires_invocation = self.job.is_some()
                || self.suspended.is_some()
                || self.attention.awaiting_invocation();
            let interjected = !requires_invocation
                && self
                    .voice
                    .as_ref()
                    .is_some_and(|l| l.gate.as_ref().is_some_and(|g| g.speaking()));
            if live && interjected {
                // Open chat allows speech detection to interrupt playback.
                self.interrupt_playback();
                set(self.status, "已听到插话 · 停止朗读");
                return;
            }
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
                        "边听边读 · 请以「瓦力」开头，或按 Cmd+D 打断"
                    } else if live {
                        "边听边读 · 可直接插话或按 Cmd+D 打断"
                    } else {
                        "朗读中 · 语音打断受限，按 Cmd+D"
                    },
                );
            }
        } else {
            // The queue is drained: if the last sentence has finished reading
            // (resume_voice cleared in the branch above) the answering side
            // is done with this reply.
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
}
