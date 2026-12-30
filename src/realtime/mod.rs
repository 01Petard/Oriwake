// [INPUT]: 实时事件与传输接口。
// [OUTPUT]: 协调双工会话、打断和重连。
// [POS]: 连接输入事件、对话状态与传输协议。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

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
#![allow(
    dead_code,
    reason = "Duplex helpers await full app wiring; the realtime check drives Link directly"
)]
pub mod doubao;
pub mod live;
pub mod ws;

use std::{collections::VecDeque, time::Duration, time::Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum ChannelEvent {
    /// Live recognition preview. Never interrupts anything.
    SpeechPartial {
        turn: u64,
        text: String,
    },
    /// A committed utterance. May start a turn.
    SpeechFinal {
        turn: u64,
        text: String,
    },
    /// Incremental reply text or audio from the answering side.
    ReplyChunk {
        reply: u64,
        text: String,
    },
    /// Native bidirectional audio: a reply chunk spoken by the model.
    ReplyAudio {
        reply: u64,
        samples: Vec<f32>,
        rate: u32,
    },
    ReplyDone {
        reply: u64,
    },
    /// The answering side stopped producing this reply (barge-in or cancel).
    ReplyInterrupted {
        reply: u64,
    },
    /// Capability degraded: the named realtime feature fell back locally.
    Degraded {
        feature: &'static str,
        reason: String,
    },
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
            ChannelEvent::ReplyChunk { .. } | ChannelEvent::ReplyAudio { .. } | ChannelEvent::ReplyDone { .. } => {
                Decision::Deliver
            }
            ChannelEvent::ReplyInterrupted { .. } | ChannelEvent::Degraded { .. } => Decision::Ignore,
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
    pub fn degraded(&self) -> &[(&'static str, String)] {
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
    fn with_factory(url: &str, factory: Box<dyn FnMut(&str) -> Result<Box<dyn Session>, String>>) -> Self {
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
        if self.session.is_none() && self.next_dial.is_some_and(|t| Instant::now() >= t) {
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
                            self.queue
                                .push_back(ChannelEvent::SpeechFinal { turn: self.turns, text });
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
mod tests;
