// [INPUT]: AVAudioEngine、Speech和会话状态。
// [OUTPUT]: 连接系统听写、豆包采音与播报。
// [POS]: 由 actions 开麦，tick 接收听写事件。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

pub(super) mod input;
mod playback;
use super::*;
pub(super) use playback::{PcmPlayer, Reader, wav};

unsafe fn microphone(tx: UiSender, id: u64) {
    let grant = RcBlock::new(move |allowed: Bool| {
        let _ = tx.send(Event::Auth(id, allowed.as_bool()));
    });
    let _: () = msg_send![class!(AVCaptureDevice),requestAccessForMediaType:&*ns("soun"),completionHandler:&*grant];
}
pub unsafe fn authorize(tx: UiSender, id: u64) {
    let block = RcBlock::new(move |status: isize| {
        if status == 3 {
            microphone(tx.clone(), id)
        } else {
            let _ = tx.send(Event::SpeechError(id, "请在隐私与安全性中允许语音识别".into()));
        }
    });
    let _: () = msg_send![class!(SFSpeechRecognizer),requestAuthorization:&*block];
}
enum Destination {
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
    heard: bool,
    hint: &'static str,
    // 看门狗复活标记：仅允许重启输入引擎一次，连续失败仍判定麦克风故障。
    revived: bool,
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
            if self.doubao
                && let Ok(s) = self.sink.lock()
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
                let _ = tx.send(Event::Speech(id, vec![(*string).to_string()], done.as_bool()));
            }
        }
        if !err.is_null() && !ended.swap(true, Ordering::AcqRel) {
            let domain: *const NSString = msg_send![err, domain];
            let code: isize = msg_send![err, code];
            let _ = tx.send(Event::SpeechError(id, apple_error(&(*domain).to_string(), code)));
        }
    });

    msg_send![r,recognitionTaskWithRequest:req,resultHandler:&*cb]
}
fn apple_error(domain: &str, code: isize) -> String {
    let reason = match (domain, code) {
        ("kAFAssistantErrorDomain", 1101 | 1107) => "系统听写连接失效，请检查系统听写设置",
        ("kAFAssistantErrorDomain", 1110) => "未听清，请重新开麦",
        ("kAFAssistantErrorDomain", 1700) => "请允许语音识别",
        ("kLSRErrorDomain", 102) => "请安装中文听写资源",
        ("kLSRErrorDomain", 201) => "请在键盘设置中启用听写",
        _ => "系统听写失败，请重新开麦",
    };
    format!("{reason} · {code}")
}
impl Listener {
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
        match &mut s.destination {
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
        let ok: Bool = msg_send![input,setVoiceProcessingEnabled:Bool::YES,error:std::ptr::null_mut::<Obj>()];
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

    let recognizer = system_recognizer()?;
    let req = request();
    let task = recognize(&recognizer, &req, tx, id);
    let apple = Some(Apple { task, recognizer });
    let destination = Destination::Apple(req);
    let sink = Arc::new(Mutex::new(AudioSink { destination }));
    let level = Arc::new(input::Meter::default());
    let meter = level.clone();
    let writer = sink.clone();
    let tap = RcBlock::new(move |pcm: Obj, _: Obj| {
        let samples = if interleaved.as_bool() { &[][..] } else { channel(&*pcm) };
        meter.measure(samples);
        if let Ok(s) = writer.try_lock() {
            match &s.destination {
                Destination::Apple(req) => {
                    let _: () = msg_send![&**req,appendAudioPCMBuffer:pcm];
                }
                Destination::Doubao(client) => client.send_audio(samples, rate as u32),
            }
        }
    });
    let _: () = msg_send![input,installTapOnBus:0usize,bufferSize:1024u32,format:format,block:&*tap];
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
        heard: false,
        hint: "",
        revived: false,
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
    let processed: Bool = msg_send![input,setVoiceProcessingEnabled:Bool::YES,error:std::ptr::null_mut::<Obj>()];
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
    }));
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
    let _: () = msg_send![input,installTapOnBus:0usize,bufferSize:1024u32,format:format,block:&*tap];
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
        heard: false,
        hint: "",
        revived: false,
        doubao: true,
    })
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
                if !v.doubao && self.voice_timing.is_none() {
                    let t = crate::diagnostics::performance::Span::new("local_asr");
                    t.record("first_audio", serde_json::json!({"mic":self.mic}));
                    self.voice_timing = Some(t);
                }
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
        if self.attention.awaiting_invocation()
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
            Some(_) if !v.hint.is_empty() && self.last_input.elapsed().as_secs() >= 2 => "未听清 · 请再说一次",
            None if !v.heard && self.last_input.elapsed().as_secs() >= 4 => "未检测到声音 · 请检查麦克风输入",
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
        let inline = self.utterance.as_ref().map(|d| d.inline).unwrap_or(current.is_empty());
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
        if let Some(t) = &self.voice_timing {
            let silence = self
                .voice
                .as_ref()
                .and_then(|v| v.last_audio)
                .map(|at| at.elapsed().as_millis());
            t.record("transcript_commit", serde_json::json!({"silence_ms":silence}));
        }
        if let Some(v) = &mut self.voice {
            v.last_audio = None;
            v.hint = "";
        }
        self.route_input_from(draft.text, false, "local_asr");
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
        if self.job.is_none() && !self.session.busy && !self.conversation.session.busy && self.resume_voice.is_none() {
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
        let transcript = choose(options, &targets.iter().map(String::as_str).collect::<Vec<_>>());
        crate::desktop::navigation::spoken_app_name(transcript).into_owned()
    }

    pub(super) unsafe fn speech_failure(&mut self, reason: &str) {
        if let Some(t) = self.voice_timing.take() {
            t.record("speech_error", serde_json::json!({}));
        }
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
        self.voice_timing = None;
        self.input_router.finish_preview();
        self.attention.end_utterance();
        if !self.mic_on {
            return;
        }
        // 豆包全双工会话一次连接持续多轮，不需要像系统听写那样重建识别器。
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
        let live = self.voice.as_ref().is_some_and(|l| l.processed);
        let requires_invocation =
            self.job.is_some() || self.suspended.is_some() || self.attention.awaiting_invocation();

        // 系统朗读逐句启动。插话由通过回声过滤的听写事件触发。
        if !self.reader.busy()
            && let Some(part) = self.playback.next()
        {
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
            if self.voice.is_some() && !self.session.busy && !self.conversation.session.busy && self.job.is_none() {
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
    let fmt: Retained<AnyObject> = msg_send![fmt,initStandardFormatWithSampleRate:48000f64,channels:1u32];
    let pcm: Allocated<AnyObject> = msg_send![class!(AVAudioPCMBuffer), alloc];
    let pcm: Retained<AnyObject> = msg_send![pcm,initWithPCMFormat:&*fmt,frameCapacity:480u32];
    let _: () = msg_send![&*pcm,setFrameLength:480u32];
    let data: *const *mut f32 = msg_send![&*pcm, floatChannelData];
    assert!(!data.is_null() && !(*data).is_null());

    let mut detector = crate::diagnostics::onset::Onset::default();
    for i in 0..24 {
        for j in 0..480 {
            (*data)
                .add(j)
                .write(if i < 12 { 0. } else { 0.15 * (j as f32 * 0.1).sin() })
        }
        assert_eq!(detector.feed(channel(&pcm), 48000.), i == 15)
    }
    println!("synthetic AVAudioPCMBuffer onset verified");
}

#[cfg(test)]
mod tests;

mod dictation;
pub(in crate::native) use dictation::*;
