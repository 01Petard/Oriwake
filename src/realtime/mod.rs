// The duplex conversation seam: voice, typing, task execution and instant
// Q&A all surface as one ordered event stream through a `Transport`. The
// local pipeline (on-device ASR → intent routing → streaming TTS reader) is
// the first implementation and the degradation path; a realtime audio model
// (websocket speech-to-speech) can later satisfy the same trait without
// touching the coordinator or the UI.
//
// The state machine here owns the rules that previously lived scattered in
// the event loop: only accepted speech interrupts a task, filler and
// backchannels never interrupt, and playback interruption is keyed to a
// committed transcript, not an energy spike.
#![allow(dead_code, reason = "Duplex helpers await full app wiring; the realtime check drives Link directly")]
pub mod doubao;
pub mod live;
pub mod ws;

use std::{collections::VecDeque, time::Duration, time::Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum ChannelEvent {
    /// Live recognition preview. Never interrupts anything.
    SpeechPartial { turn: u64, text: String },
    /// A committed utterance. May start a turn.
    SpeechFinal { turn: u64, text: String },
    /// Incremental reply text or audio from the answering side.
    ReplyChunk { reply: u64, text: String },
    /// Native bidirectional audio: a reply chunk spoken by the model.
    ReplyAudio { reply: u64, samples: Vec<f32>, rate: u32 },
    ReplyDone { reply: u64 },
    /// The answering side stopped producing this reply (barge-in or cancel).
    ReplyInterrupted { reply: u64 },
    /// Capability degraded: the named realtime feature fell back locally.
    Degraded { feature: &'static str, reason: String },
}

/// One side of the duplex link. The local pipeline and a websocket realtime
/// model both implement this; the coordinator cannot tell them apart.
pub trait Transport {
    /// Feed microphone audio (already echo-processed when AEC is active).
    fn send_audio(&mut self, pcm: &[f32], sample_rate: u32);
    /// Continuous vision: one timestamped screen frame for the realtime model.
    fn send_video(&mut self, _frame: &VideoFrame) {}
    /// Typed input bypasses recognition entirely.
    fn send_text(&mut self, text: &str);
    /// Barge-in: the user spoke over the reply.
    fn interrupt(&mut self);
    fn poll(&mut self) -> Option<ChannelEvent>;
}

/// What the coordinator decided to do with an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Ignore,
    /// Pause the spoken reply; recognition continues.
    PauseReply,
    /// Stop the reply and hand the utterance to the work queue.
    StartTurn,
    /// Append reply output to the active answer.
    Deliver,
}

/// Duplex coordination state. Pure logic: no I/O, fully testable.
#[derive(Default)]
pub struct Duplex {
    turns: u64,
    replies: u64,
    /// Reply currently being produced or played.
    active_reply: Option<u64>,
    /// A committed utterance is being executed as a task.
    task_running: bool,
    queue: VecDeque<ChannelEvent>,
}

impl Duplex {
    pub fn open(&mut self, text: &str) -> ChannelEvent {
        self.turns += 1;
        ChannelEvent::SpeechFinal {
            turn: self.turns,
            text: text.to_owned(),
        }
    }
    pub fn reply(&mut self, chunk: &str) -> ChannelEvent {
        if self.active_reply.is_none() {
            self.replies += 1;
            self.active_reply = Some(self.replies);
        }
        ChannelEvent::ReplyChunk {
            reply: self.active_reply.unwrap(),
            text: chunk.to_owned(),
        }
    }
    pub fn reply_done(&mut self) -> Option<ChannelEvent> {
        let reply = self.active_reply.take()?;
        Some(ChannelEvent::ReplyDone { reply })
    }
    pub fn active_reply(&self) -> Option<u64> {
        self.active_reply
    }
    pub fn task_running(&self) -> bool {
        self.task_running
    }
    pub fn set_task(&mut self, running: bool) {
        self.task_running = running;
    }

    /// Decide what an incoming recognition event does. The rules match the
    /// native event loop:
    /// - partials never interrupt (a spike is not addressing);
    /// - filler and backchannels never interrupt a task or reply;
    /// - a final utterance stops the reply at once and enters the queue.
    pub fn admit(&mut self, event: &ChannelEvent, filler: bool) -> Decision {
        match event {
            ChannelEvent::SpeechPartial { .. } => Decision::Ignore,
            ChannelEvent::SpeechFinal { .. } => {
                if filler {
                    return Decision::Ignore;
                }
                if self.active_reply.is_some() {
                    return Decision::PauseReply;
                }
                Decision::StartTurn
            }
            ChannelEvent::ReplyChunk { .. }
            | ChannelEvent::ReplyAudio { .. }
            | ChannelEvent::ReplyDone { .. } => Decision::Deliver,
            ChannelEvent::ReplyInterrupted { .. } | ChannelEvent::Degraded { .. } => {
                Decision::Ignore
            }
        }
    }

    /// Apply a barge-in: the active reply is cut and queued as interrupted.
    pub fn barge_in(&mut self) -> Option<ChannelEvent> {
        let reply = self.active_reply.take()?;
        Some(ChannelEvent::ReplyInterrupted { reply })
    }

    pub fn push(&mut self, event: ChannelEvent) {
        self.queue.push_back(event);
    }
    pub fn next(&mut self) -> Option<ChannelEvent> {
        self.queue.pop_front()
    }
}

/// The local degradation path: wraps the on-device ASR turn stream and the
/// neural/system TTS reader as a `Transport`. Every capability reports
/// degradation through the channel instead of failing silently.
pub struct LocalPipeline {
    events: VecDeque<ChannelEvent>,
    turn: u64,
    replies: u64,
    degraded: Vec<(&'static str, String)>,
}
impl LocalPipeline {
    pub fn new() -> Self {
        Self::default()
    }
    /// Record that a capability runs locally instead of realtime.
    pub fn degrade(&mut self, feature: &'static str, reason: impl Into<String>) {
        let reason = reason.into();
        self.events.push_back(ChannelEvent::Degraded {
            feature,
            reason: reason.clone(),
        });
        self.degraded.push((feature, reason));
    }
    pub fn degraded(&self) -> &[( &'static str, String)] {
        &self.degraded
    }
    /// Feed a committed recognition result (from `Event::Speech`).
    pub fn heard(&mut self, text: &str, done: bool) {
        if done {
            self.turn += 1;
            let turn = self.turn;
            self.events.push_back(ChannelEvent::SpeechFinal {
                turn,
                text: text.to_owned(),
            });
        } else {
            self.events.push_back(ChannelEvent::SpeechPartial {
                turn: self.turn + 1,
                text: text.to_owned(),
            });
        }
    }
    /// Emit a reply chunk as the answering side of the local pipeline.
    pub fn reply_chunk(&mut self, text: &str) -> u64 {
        self.replies += 1;
        let reply = self.replies;
        self.events.push_back(ChannelEvent::ReplyChunk {
            reply,
            text: text.to_owned(),
        });
        reply
    }
}
impl Default for LocalPipeline {
    fn default() -> Self {
        Self {
            events: VecDeque::new(),
            turn: 0,
            replies: 0,
            degraded: Vec::new(),
        }
    }
}
impl Transport for LocalPipeline {
    fn send_audio(&mut self, _: &[f32], _: u32) {
        // Audio flows through the native microphone tap, not this trait.
    }
    fn send_text(&mut self, text: &str) {
        self.heard(text, true);
    }
    fn interrupt(&mut self) {
        if let Some(reply) = self.events.iter().rev().find_map(|e| match e {
            ChannelEvent::ReplyChunk { reply, .. } => Some(*reply),
            _ => None,
        }) {
            self.events.push_back(ChannelEvent::ReplyInterrupted { reply });
        }
    }
    fn poll(&mut self) -> Option<ChannelEvent> {
        self.events.pop_front()
    }
}

// ---- Realtime adapter: websocket model with local fallback ----

/// One continuous-vision frame. `seq` and `captured_ms` let the gateway
/// detect gaps; `image` is the encoded JPEG/PNG payload.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoFrame {
    pub seq: u64,
    pub captured_ms: u64,
    pub width: u32,
    pub height: u32,
    pub image: Vec<u8>,
}

/// Outgoing realtime traffic.
pub enum Msg {
    /// One audio chunk; `rate` travels in the binary header (16 kHz mono
    /// expected, other rates forwarded verbatim for the gateway to resample).
    Audio { samples: Vec<f32>, rate: u32 },
    /// One screen frame for continuous video input.
    Video(VideoFrame),
    /// Typed input or control text, as a JSON text frame.
    Text(String),
    /// Barge-in: stop the current server-side reply.
    Interrupt,
}

/// Inbound realtime traffic, decoded from gateway frames.
#[derive(Debug, PartialEq)]
pub enum ServerEvent {
    /// Recognition result (partial preview or committed utterance).
    Speech { text: String, done: bool },
    /// Answering-side output; `done` closes the current reply.
    Reply { text: String, done: bool },
    /// Native audio output from the realtime model.
    ReplyAudio { samples: Vec<f32>, rate: u32 },
    /// The connection is gone (handshake refused, IO error, server close).
    Closed(String),
}

/// One live realtime connection. Implemented by the TCP websocket worker
/// (`ws::dial`) and by test doubles; `Link` cannot tell them apart.
pub trait Session {
    fn send(&mut self, msg: Msg) -> Result<(), String>;
    /// Poll one inbound event; `Ok(None)` = nothing within `timeout`.
    fn recv(&mut self, timeout: Duration) -> Result<Option<ServerEvent>, String>;
    /// Drop the connection without waiting for a close handshake.
    fn close(&mut self);
}

/// Reconnect delays: 250 ms doubling to an 8 s cap, reset on success. The
/// base is injectable so tests can exercise the schedule instantly.
struct Backoff {
    attempt: u32,
    base: Duration,
}
impl Backoff {
    fn new(base: Duration) -> Self {
        Self { attempt: 0, base }
    }
    fn next_delay(&mut self) -> Duration {
        let delay = self.base * (1u32 << self.attempt.min(5));
        self.attempt += 1;
        delay
    }
    fn reset(&mut self) {
        self.attempt = 0;
    }
}

/// The transport the App would hold once a realtime gateway is deployed:
/// websocket while reachable, the local ASR/TTS pipeline otherwise. Every
/// switch between the two is announced as a `Degraded` event — degradation
/// is visible, never silent. Dialing happens from `poll`, so the caller's
/// thread is never blocked by connect timeouts.
pub struct Link {
    url: String,
    factory: Box<dyn FnMut(&str) -> Result<Box<dyn Session>, String>>,
    session: Option<Box<dyn Session>>,
    fallback: LocalPipeline,
    backoff: Backoff,
    next_dial: Option<Instant>,
    turns: u64,
    replies: u64,
    active_reply: Option<u64>,
    announce_outage: bool,
    queue: VecDeque<ChannelEvent>,
}

impl Link {
    pub fn new(url: &str) -> Self {
        Self::with_factory(url, Box::new(ws::dial))
    }
    fn with_factory(
        url: &str,
        factory: Box<dyn FnMut(&str) -> Result<Box<dyn Session>, String>>,
    ) -> Self {
        Self {
            url: url.to_owned(),
            factory,
            session: None,
            fallback: LocalPipeline::new(),
            backoff: Backoff::new(Duration::from_millis(250)),
            next_dial: Some(Instant::now()),
            turns: 0,
            replies: 0,
            active_reply: None,
            announce_outage: false,
            queue: VecDeque::new(),
        }
    }
    /// True while a websocket session object is held (the worker may still
    /// be handshaking; connection failure surfaces as `Closed`).
    pub fn live(&self) -> bool {
        self.session.is_some()
    }
    /// Enter the degraded state: drop the session, schedule a retry and
    /// announce the outage once until the websocket comes back.
    fn go_local(&mut self, reason: String) {
        if let Some(mut session) = self.session.take() {
            session.close();
        }
        self.next_dial = Some(Instant::now() + self.backoff.next_delay());
        if !self.announce_outage {
            self.announce_outage = true;
            self.queue.push_back(ChannelEvent::Degraded {
                feature: "realtime_audio",
                reason,
            });
        }
    }
}

impl Transport for Link {
    fn send_audio(&mut self, pcm: &[f32], sample_rate: u32) {
        let Some(session) = &mut self.session else {
            return; // the local pipeline taps the microphone directly
        };
        let msg = Msg::Audio {
            samples: pcm.to_vec(),
            rate: sample_rate,
        };
        if session.send(msg).is_err() {
            self.go_local("实时通道发送失败".into());
        }
    }
    fn send_text(&mut self, text: &str) {
        let Some(session) = &mut self.session else {
            self.fallback.send_text(text);
            return;
        };
        let json = serde_json::json!({ "type": "text", "text": text }).to_string();
        match session.send(Msg::Text(json)) {
            Ok(()) => {} // the gateway answers with reply events
            Err(reason) => {
                self.go_local(reason);
                self.fallback.send_text(text);
            }
        }
    }
    fn send_video(&mut self, frame: &VideoFrame) {
        let Some(session) = &mut self.session else {
            return;
        };
        if session.send(Msg::Video(frame.clone())).is_err() {
            self.go_local("实时通道视频发送失败".into());
        }
    }
    fn interrupt(&mut self) {
        if let Some(session) = &mut self.session {
            let _ = session.send(Msg::Interrupt);
        }
        self.fallback.interrupt();
    }
    fn poll(&mut self) -> Option<ChannelEvent> {
        // Dial when due; the factory spawns the worker without blocking.
        if self.session.is_none()
            && self.next_dial.is_some_and(|t| Instant::now() >= t)
        {
            self.next_dial = None;
            match (self.factory)(&self.url) {
                Ok(session) => {
                    self.backoff.reset();
                    self.announce_outage = false;
                    self.session = Some(session);
                }
                Err(reason) => self.go_local(reason),
            }
        }
        if let Some(session) = &mut self.session {
            while let Ok(Some(event)) = session.recv(Duration::ZERO) {
                match event {
                    ServerEvent::Speech { text, done } => {
                        if done {
                            self.turns += 1;
                            self.queue.push_back(ChannelEvent::SpeechFinal {
                                turn: self.turns,
                                text,
                            });
                        } else {
                            self.queue.push_back(ChannelEvent::SpeechPartial {
                                turn: self.turns + 1,
                                text,
                            });
                        }
                    }
                    ServerEvent::Reply { text, done } => {
                        if self.active_reply.is_none() {
                            self.replies += 1;
                            self.active_reply = Some(self.replies);
                        }
                        if !text.is_empty() {
                            self.queue.push_back(ChannelEvent::ReplyChunk {
                                reply: self.active_reply.unwrap(),
                                text,
                            });
                        }
                        if done {
                            let reply = self.active_reply.take().unwrap();
                            self.queue.push_back(ChannelEvent::ReplyDone { reply });
                        }
                    }
                    ServerEvent::ReplyAudio { samples, rate } => {
                        if self.active_reply.is_none() {
                            self.replies += 1;
                            self.active_reply = Some(self.replies);
                        }
                        self.queue.push_back(ChannelEvent::ReplyAudio {
                            reply: self.active_reply.unwrap(),
                            samples,
                            rate,
                        });
                    }
                    ServerEvent::Closed(reason) => {
                        self.go_local(reason);
                        break;
                    }
                }
            }
        }
        self.queue.pop_front().or_else(|| self.fallback.poll())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partials_never_interrupt() {
        let mut duplex = Duplex::default();
        let partial = ChannelEvent::SpeechPartial {
            turn: 1,
            text: "打开".into(),
        };
        assert_eq!(duplex.admit(&partial, false), Decision::Ignore);
    }

    #[test]
    fn filler_never_interrupts_task_or_reply() {
        let mut duplex = Duplex::default();
        duplex.reply("正在打开访达");
        let filler = ChannelEvent::SpeechFinal {
            turn: 1,
            text: "好的好的".into(),
        };
        assert_eq!(duplex.admit(&filler, true), Decision::Ignore);
    }

    #[test]
    fn committed_speech_pauses_then_starts_turns() {
        let mut duplex = Duplex::default();
        let reply = duplex.reply("第一句话");
        assert_eq!(reply, ChannelEvent::ReplyChunk {
            reply: 1,
            text: "第一句话".into()
        });
        let utterance = ChannelEvent::SpeechFinal {
            turn: 1,
            text: "停下来".into(),
        };
        assert_eq!(duplex.admit(&utterance, false), Decision::PauseReply);
        assert!(duplex.barge_in().is_some());
        // With no active reply the same utterance starts a turn.
        assert_eq!(duplex.admit(&utterance, false), Decision::StartTurn);
    }

    #[test]
    fn reply_lifecycle_is_sequential() {
        let mut duplex = Duplex::default();
        duplex.reply("一");
        duplex.reply("二");
        let done = duplex.reply_done().expect("reply done");
        assert_eq!(done, ChannelEvent::ReplyDone { reply: 1 });
        assert!(duplex.reply_done().is_none());
        assert!(duplex.active_reply().is_none());
    }

    #[test]
    fn local_pipeline_reports_degradation() {
        let mut pipeline = LocalPipeline::new();
        pipeline.degrade("realtime_audio", "本地降级：ASR+TTS 管线");
        pipeline.degrade("streaming_tts", "模型缺失，使用系统朗读");
        assert_eq!(pipeline.degraded().len(), 2);
        for _ in 0..2 {
            assert!(matches!(pipeline.poll(), Some(ChannelEvent::Degraded { .. })));
        }
        assert!(pipeline.poll().is_none());
    }

    #[test]
    fn local_pipeline_streams_partial_then_final() {
        let mut pipeline = LocalPipeline::new();
        pipeline.heard("打开访", false);
        pipeline.heard("打开访达", true);
        assert_eq!(
            pipeline.poll(),
            Some(ChannelEvent::SpeechPartial {
                turn: 1,
                text: "打开访".into()
            })
        );
        assert_eq!(
            pipeline.poll(),
            Some(ChannelEvent::SpeechFinal {
                turn: 1,
                text: "打开访达".into()
            })
        );
    }

    #[test]
    fn typed_input_is_a_final_turn() {
        let mut pipeline = LocalPipeline::new();
        pipeline.send_text("保存到桌面");
        assert!(matches!(
            pipeline.poll(),
            Some(ChannelEvent::SpeechFinal { turn: 1, .. })
        ));
    }

    #[test]
    fn interrupt_targets_last_reply() {
        let mut pipeline = LocalPipeline::new();
        pipeline.heard("hi", true);
        pipeline.reply_chunk("chunk");
        pipeline.interrupt();
        let mut got_interrupted = false;
        while let Some(event) = pipeline.poll() {
            if matches!(event, ChannelEvent::ReplyInterrupted { reply: 1 }) {
                got_interrupted = true;
            }
        }
        assert!(got_interrupted);
    }

    #[test]
    fn task_state_gates_through_coordination() {
        let mut duplex = Duplex::default();
        duplex.set_task(true);
        assert!(duplex.task_running());
        let event = ChannelEvent::SpeechFinal {
            turn: 1,
            text: "取消".into(),
        };
        // A task being busy still yields StartTurn here; the harness keeps
        // task state alive across barge-ins (matching native behavior).
        assert_eq!(duplex.admit(&event, false), Decision::StartTurn);
        duplex.set_task(false);
        assert!(!duplex.task_running());
    }

    // ---- Link (websocket with local fallback) ----

    struct Mock {
        inbox: Vec<ServerEvent>,
        fail_send: bool,
        sent: Vec<Msg>,
    }
    impl Mock {
        fn ok() -> Box<dyn Session> {
            Box::new(Self {
                inbox: Vec::new(),
                fail_send: false,
                sent: Vec::new(),
            })
        }
    }
    impl Session for Mock {
        fn send(&mut self, msg: Msg) -> Result<(), String> {
            if self.fail_send {
                Err("断线".into())
            } else {
                self.sent.push(msg);
                Ok(())
            }
        }
        fn recv(&mut self, _: Duration) -> Result<Option<ServerEvent>, String> {
            Ok(if self.inbox.is_empty() {
                None
            } else {
                Some(self.inbox.remove(0))
            })
        }
        fn close(&mut self) {}
    }

    #[test]
    fn backoff_doubles_caps_and_resets() {
        let mut b = Backoff::new(Duration::from_millis(250));
        let ms = |d: Duration| d.as_millis();
        assert_eq!(ms(b.next_delay()), 250);
        assert_eq!(ms(b.next_delay()), 500);
        assert_eq!(ms(b.next_delay()), 1000);
        assert_eq!(ms(b.next_delay()), 2000);
        assert_eq!(ms(b.next_delay()), 4000);
        assert_eq!(ms(b.next_delay()), 8000);
        assert_eq!(ms(b.next_delay()), 8000, "封顶 8s");
        b.reset();
        assert_eq!(ms(b.next_delay()), 250);
    }

    #[test]
    fn unreachable_gateway_degrades_then_routes_locally() {
        let mut link = Link::with_factory("ws://127.0.0.1:1/x", Box::new(|_| Err("拒绝".into())));
        // The first poll attempts the dial, fails, and announces the outage.
        assert!(matches!(
            link.poll(),
            Some(ChannelEvent::Degraded { feature: "realtime_audio", .. })
        ));
        link.send_text("打开访达");
        assert!(matches!(
            link.poll(),
            Some(ChannelEvent::SpeechFinal { turn: 1, .. })
        ));
    }

    #[test]
    fn broken_session_announces_outage_once_then_goes_local() {
        let mut link = Link::with_factory("ws://x", Box::new(|_| {
            Ok(Box::new(Mock {
                inbox: Vec::new(),
                fail_send: true,
                sent: Vec::new(),
            }) as Box<dyn Session>)
        }));
        link.poll(); // dial succeeds
        link.send_text("暂停"); // send fails → outage
        assert!(matches!(link.poll(), Some(ChannelEvent::Degraded { .. })));
        let routed = link.poll();
        assert!(matches!(
            routed,
            Some(ChannelEvent::SpeechFinal { turn: 1, .. })
        ), "断线后的输入走本地管线: {routed:?}");
        // The outage is announced once, not on every local turn.
        link.send_text("继续");
        assert!(matches!(
            link.poll(),
            Some(ChannelEvent::SpeechFinal { turn: 2, .. })
        ));
    }

    #[test]
    fn server_events_map_in_order() {
        let mut link = Link::with_factory("ws://x", Box::new(|_| {
            Ok(Box::new(Mock {
                inbox: vec![
                    ServerEvent::Speech {
                        text: "打开访".into(),
                        done: false,
                    },
                    ServerEvent::Speech {
                        text: "打开访达".into(),
                        done: true,
                    },
                    ServerEvent::Reply {
                        text: "好的".into(),
                        done: false,
                    },
                    ServerEvent::Reply {
                        text: String::new(),
                        done: true,
                    },
                ],
                fail_send: false,
                sent: Vec::new(),
            }) as Box<dyn Session>)
        }));
        let mut events = Vec::new();
        while let Some(event) = link.poll() {
            events.push(event);
        }
        assert_eq!(
            events,
            vec![
                ChannelEvent::SpeechPartial {
                    turn: 1,
                    text: "打开访".into()
                },
                ChannelEvent::SpeechFinal {
                    turn: 1,
                    text: "打开访达".into()
                },
                ChannelEvent::ReplyChunk {
                    reply: 1,
                    text: "好的".into()
                },
                ChannelEvent::ReplyDone { reply: 1 },
            ]
        );
    }

    #[test]
    fn closed_session_degrades_and_retries_later() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let dials = calls.clone();
        let mut link = Link::with_factory("ws://x", Box::new(move |_| {
            dials.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(Box::new(Mock {
                inbox: vec![ServerEvent::Closed("服务端关闭连接".into())],
                fail_send: false,
                sent: Vec::new(),
            }) as Box<dyn Session>) // each dial hands back a session that dies at once
        }));
        // The dial succeeds but the session dies at once: the same poll
        // announces the outage.
        assert!(matches!(link.poll(), Some(ChannelEvent::Degraded { .. })));
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "失败后退避，不会立即重拨"
        );
        // Typed input still works through the local pipeline meanwhile.
        link.send_text("取消");
        assert!(matches!(
            link.poll(),
            Some(ChannelEvent::SpeechFinal { turn: 1, .. })
        ));
    }

    #[test]
    fn video_and_reply_audio_travel_over_the_realtime_link() {
        struct Rec {
            inbox: Vec<ServerEvent>,
            seen: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
        }
        impl Session for Rec {
            fn send(&mut self, msg: Msg) -> Result<(), String> {
                let tag = match msg {
                    Msg::Audio { .. } => "audio",
                    Msg::Video(_) => "video",
                    Msg::Text(_) => "text",
                    Msg::Interrupt => "interrupt",
                };
                self.seen.lock().unwrap().push(tag);
                Ok(())
            }
            fn recv(&mut self, _: Duration) -> Result<Option<ServerEvent>, String> {
                Ok(if self.inbox.is_empty() {
                    None
                } else {
                    Some(self.inbox.remove(0))
                })
            }
            fn close(&mut self) {}
        }
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = seen.clone();
        let mut link = Link::with_factory(
            "ws://x",
            Box::new(move |_| {
                Ok(Box::new(Rec {
                    inbox: vec![ServerEvent::ReplyAudio {
                        samples: vec![0.5, -0.25],
                        rate: 16000,
                    }],
                    seen: recorder.clone(),
                }) as Box<dyn Session>)
            }),
        );
        // The first poll dials and drains the waiting native audio chunk.
        let event = link.poll();
        let frame = VideoFrame {
            seq: 1,
            captured_ms: 25,
            width: 1728,
            height: 1117,
            image: vec![0xFF, 0xD8, 0xFF, 0xD9],
        };
        link.send_video(&frame);
        link.send_audio(&[0.1], 48000);
        assert!(
            matches!(&event, Some(ChannelEvent::ReplyAudio { reply: 1, samples, rate: 16000 }) if samples == &vec![0.5, -0.25]),
            "unexpected event: {event:?}"
        );
        assert_eq!(&*seen.lock().unwrap(), &["video", "audio"]);
        let mut duplex = Duplex::default();
        assert_eq!(
            duplex.admit(
                &ChannelEvent::ReplyAudio {
                    reply: 1,
                    samples: vec![0.5],
                    rate: 16000,
                },
                false
            ),
            Decision::Deliver
        );
        // A dead video-capable link degrades instead of panicking; local
        // pipeline keeps accepting text.
        let mut dead = Link::with_factory(
            "ws://x",
            Box::new(|_| Err("离线".into())),
        );
        assert!(matches!(dead.poll(), Some(ChannelEvent::Degraded { .. })));
        dead.send_video(&frame);
        dead.send_text("继续");
        assert!(matches!(
            dead.poll(),
            Some(ChannelEvent::SpeechFinal { turn: 1, .. })
        ));
    }
}
