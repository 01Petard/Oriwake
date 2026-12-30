// [INPUT]: mod.rs的公开与内部接口。
// [OUTPUT]: 验证双工会话、打断和重连。
// [POS]: 仅在测试构建中编译，由 realtime/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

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
    assert_eq!(
        reply,
        ChannelEvent::ReplyChunk {
            reply: 1,
            text: "第一句话".into()
        }
    );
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
        Some(ChannelEvent::Degraded {
            feature: "realtime_audio",
            ..
        })
    ));
    link.send_text("打开访达");
    assert!(matches!(link.poll(), Some(ChannelEvent::SpeechFinal { turn: 1, .. })));
}

#[test]
fn broken_session_announces_outage_once_then_goes_local() {
    let mut link = Link::with_factory(
        "ws://x",
        Box::new(|_| {
            Ok(Box::new(Mock {
                inbox: Vec::new(),
                fail_send: true,
                sent: Vec::new(),
            }) as Box<dyn Session>)
        }),
    );
    link.poll(); // dial succeeds
    link.send_text("暂停"); // send fails → outage
    assert!(matches!(link.poll(), Some(ChannelEvent::Degraded { .. })));
    let routed = link.poll();
    assert!(
        matches!(routed, Some(ChannelEvent::SpeechFinal { turn: 1, .. })),
        "断线后的输入走本地管线: {routed:?}"
    );
    // The outage is announced once, not on every local turn.
    link.send_text("继续");
    assert!(matches!(link.poll(), Some(ChannelEvent::SpeechFinal { turn: 2, .. })));
}

#[test]
fn server_events_map_in_order() {
    let mut link = Link::with_factory(
        "ws://x",
        Box::new(|_| {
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
        }),
    );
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
    let mut link = Link::with_factory(
        "ws://x",
        Box::new(move |_| {
            dials.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(Box::new(Mock {
                inbox: vec![ServerEvent::Closed("服务端关闭连接".into())],
                fail_send: false,
                sent: Vec::new(),
            }) as Box<dyn Session>) // each dial hands back a session that dies at once
        }),
    );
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
    assert!(matches!(link.poll(), Some(ChannelEvent::SpeechFinal { turn: 1, .. })));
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
    let mut dead = Link::with_factory("ws://x", Box::new(|_| Err("离线".into())));
    assert!(matches!(dead.poll(), Some(ChannelEvent::Degraded { .. })));
    dead.send_video(&frame);
    dead.send_text("继续");
    assert!(matches!(dead.poll(), Some(ChannelEvent::SpeechFinal { turn: 1, .. })));
}
