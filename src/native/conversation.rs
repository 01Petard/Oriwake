// [INPUT]: 独立对话请求和流式回复。
// [OUTPUT]: 展示任务执行期间的并行问答。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// The conversational channel has its own generation, request and transcript
// block. It cannot dispatch tools or invalidate the desktop executor.
use super::*;

pub(super) struct Channel {
    pub session: Session,
    request: Option<tokio::task::AbortHandle>,
    block: Option<usize>,
    started: Instant,
    model: String,
    text: String,
    question: String,
    timing: Option<crate::diagnostics::performance::Span>,
}
impl Default for Channel {
    fn default() -> Self {
        Self::with_session_id(Session::default().session_id())
    }
}

impl Channel {
    pub(super) fn with_session_id(session_id: crate::desktop::coordinator::SessionId) -> Self {
        Self {
            session: Session::with_session_id(session_id),
            request: None,
            block: None,
            started: Instant::now(),
            model: String::new(),
            text: String::new(),
            question: String::new(),
            timing: None,
        }
    }
}

impl App {
    pub(super) fn task_progress(&self) -> String {
        if self.guided_paused() {
            return "任务已暂停，输入“继续”可恢复。".into();
        }
        if let Some(job) = &self.job {
            format!(
                "正在执行：{}\n当前阶段：{}。任务仍在继续，尚未收到最终完成回执。",
                job.goal.as_deref().unwrap_or("桌面任务"),
                if self.task_activity.is_empty() {
                    "处理中"
                } else {
                    &self.task_activity
                },
            )
        } else if self.suspended.is_some() {
            "任务已暂停，输入“继续”后重新观察并执行。".into()
        } else {
            self.last_action
                .clone()
                .unwrap_or_else(|| "当前没有正在执行的任务。".into())
        }
    }

    pub(super) unsafe fn cancel_conversation(&mut self) {
        if let Some(timing) = self.conversation.timing.take() {
            timing.record("cancelled", serde_json::json!({}));
        }
        if let Some(request) = self.conversation.request.take() {
            request.abort();
        }
        if let Some(index) = self.conversation.block.take() {
            self.transcript.borrow_mut().end_parallel(index, "已打断");
            if !self.conversation.text.is_empty() {
                self.remember_item(Item::Line(
                    "Oriwake · 对话".into(),
                    format!("{}\n\n_已打断_", self.conversation.text),
                ));
            }
        }
        self.conversation.session.interrupt();
        self.conversation.text.clear();
    }

    pub(super) unsafe fn start_conversation(&mut self, question: &str) {
        // History is sent as real user/assistant messages below. The system
        // context only carries execution state and durable corrections, so the
        // same six turns are not paid for twice.
        let mut context = self.task_progress();
        context.push_str(&format!("\n{}", self.session.journal().context()));
        let notes = self.session.recent_notes();
        if !notes.is_empty() {
            context.push('\n');
            context.push_str(&notes);
        }
        let artifacts = crate::documents::artifacts::context(3);
        if !artifacts.is_empty() {
            context.push('\n');
            context.push_str(&artifacts);
        }
        let (id, history) = self.begin_conversation(question);
        let timing = crate::diagnostics::performance::Span::new("conversation_task");
        timing.record(
            "begin",
            serde_json::json!({
                "task_id":id,
                "question_bytes":question.len(),
                "context_bytes":context.len(),
                "history_messages":history.len() * 2,
                "history_bytes":history.iter()
                    .map(|(user, assistant)| user.len() + assistant.len())
                    .sum::<usize>(),
            }),
        );
        self.conversation.timing = Some(timing);
        let profile = self.profile.clone();
        let question = question.to_owned();
        let tx = self.tx.clone();
        self.conversation.request = Some(crate::services::model::spawn(async move {
            let result = profile
                .conversation(&question, &context, &history, |delta| {
                    let _ = tx.send(Event::ConversationDelta(id, delta));
                })
                .await;
            let _ = tx.send(Event::ConversationReply(id, result));
        }));
        set(self.status, "正在回答 · 执行状态保持");
    }

    unsafe fn begin_conversation(&mut self, question: &str) -> (u64, Vec<(String, String)>) {
        self.cancel_conversation();
        self.interrupt_playback();
        let (id, _) = self.conversation.session.begin(question.into());
        // Both desktop tasks and dialogue answers are recorded in the main
        // session. Use that single source so a historical question can refer
        // to a completed webpage task even though it used another channel.
        let history = self.session.recent_turns(6);
        self.conversation.question = question.to_owned();
        self.conversation.block = Some(self.transcript.borrow_mut().begin_parallel());
        self.conversation.started = Instant::now();
        self.conversation.model = self.profile.model.clone();
        (id, history)
    }

    pub(super) unsafe fn conversation_delta(&mut self, id: u64, delta: &str) {
        if !self.conversation.session.busy || self.conversation.session.revision != id {
            return;
        }
        if self.conversation.text.is_empty()
            && let Some(timing) = &self.conversation.timing
        {
            timing.record("first_delta", serde_json::json!({"task_id":id}));
        }
        self.conversation.text.push_str(delta);
        if let Some(index) = self.conversation.block {
            self.transcript.borrow_mut().parallel_delta(index, delta);
        }
        if self.settings.speak_enabled {
            self.feed_reply(delta, false);
        }
    }

    pub(super) unsafe fn finish_conversation(
        &mut self,
        id: u64,
        result: Result<(String, crate::services::model::Usage), String>,
    ) {
        if !self.conversation.session.busy || self.conversation.session.revision != id {
            return;
        }
        self.last_utterance = None;
        self.last_turn_was_conversation = result.is_ok();
        self.conversation.request = None;
        if let Some(timing) = self.conversation.timing.take() {
            let usage = result.as_ref().ok().map(|(_, usage)| usage);
            timing.record(
                "complete",
                serde_json::json!({"task_id":id,"ok":result.is_ok(),
                    "prompt_tokens":usage.map(|u| u.prompt),
                    "completion_tokens":usage.map(|u| u.completion)}),
            );
        }
        let elapsed = self.conversation.started.elapsed().as_secs_f64();
        match result {
            Ok((answer, usage)) => {
                // JSON fallback may not have emitted streaming deltas.
                if self.conversation.text.is_empty() {
                    self.conversation_delta(id, &answer);
                }
                self.conversation.session.finish(id, &answer);
                self.session.remember(&self.conversation.question, &answer);
                if let Some(index) = self.conversation.block.take() {
                    self.transcript
                        .borrow_mut()
                        .finish_parallel(index, &self.conversation.model, usage, elapsed);
                }
                self.fragment("Oriwake · 对话\n", true);
                self.append(&format!("{answer}\n\n"));
                self.last_reply = Some(answer.clone());
                self.remember_item(Item::Line("Oriwake · 对话".into(), answer));
                if self.settings.speak_enabled {
                    self.feed_reply("", true);
                }
            }
            Err(error) => {
                self.cancel_conversation();
                self.conversation_answer(
                    &format!("暂时无法回答：{error}。桌面任务状态未改变。"),
                    crate::services::model::Usage::default(),
                    elapsed,
                );
            }
        }
        self.conversation.text.clear();
        if self.mic_on {
            self.attention.refresh(self.attention_clock.elapsed());
            self.last_input = Instant::now();
        }
        if self.job.is_some() || self.suspended.is_some() {
            set(self.status, &self.task_progress());
        } else {
            set(self.status, "已回答 · 可以继续追问");
        }
        self.doubao_complete_tool();
    }

    pub(super) unsafe fn conversation_answer(
        &mut self,
        answer: &str,
        usage: crate::services::model::Usage,
        elapsed: f64,
    ) {
        self.add("Oriwake · 对话", answer);
        let mut transcript = self.transcript.borrow_mut();
        let index = transcript.last_index();
        transcript.finish_parallel(index, &self.profile.model, usage, elapsed);
    }

    // Synthetic main-thread integration check: no model, microphone, capture,
    // external app, or formal conversation history is used.
    pub(super) unsafe fn check_duplex(&mut self) {
        super::controls::clipboard::check();
        self.headless = true;
        self.demo.active = true;
        self.settings.speak_enabled = false;
        self.begin_job();
        self.job.as_mut().unwrap().goal = Some("整理资料到桌面".into());
        let token = self.job.as_ref().unwrap().cancel.clone();
        let revision = self.session.revision;
        self.add("智能体 · 调用", r#"web_search {"query":"Rust"}"#);
        self.add("你", "为什么用 Rust？");
        let (first, _) = self.begin_conversation("为什么用 Rust？");
        self.last_utterance = Some(("先回答刚才的问题".into(), Instant::now()));
        self.conversation_delta(first, "因为");
        self.add("智能体 · 结果", "已获得搜索结果");
        self.transcript.borrow().check_running_steps(1);
        self.add("智能体 · 调用", r#"read_page {"url":"https://example.com"}"#);
        self.conversation_delta(first, "安全。");
        self.finish_conversation(
            first,
            Ok((
                "因为安全。".into(),
                crate::services::model::Usage {
                    prompt: 4,
                    completion: 3,
                },
            )),
        );
        assert!(self.last_utterance.is_none());
        self.transcript.borrow().check_running_steps(2);
        assert!(self.job.is_some() && token.check().is_ok());
        assert_eq!(self.session.revision, revision);
        assert!(self.session.recent(6).contains("因为安全"));
        self.submit("做到哪一步了？".into());
        assert!(self.job.is_some() && token.check().is_ok());
        self.transcript.borrow().check_running_steps(2);

        let (old, _) = self.begin_conversation("第一问");
        self.conversation_delta(old, "旧回答");
        let (current, _) = self.begin_conversation("第二问");
        self.conversation_delta(old, "不应显示");
        self.finish_conversation(old, Ok(("不应记住".into(), crate::services::model::Usage::default())));
        assert!(self.conversation.text.is_empty());
        assert!(self.conversation.session.busy);
        self.conversation_delta(current, "新回答");
        self.cancel_conversation();
        assert!(self.job.is_some() && token.check().is_ok());
        self.finish_conversation(
            current,
            Ok(("迟到回答".into(), crate::services::model::Usage::default())),
        );
        assert!(!self.conversation.session.busy);
        assert!(!self.session.recent(6).contains("迟到回答"));

        let (last, _) = self.begin_conversation("还在吗？");
        self.stop();
        self.conversation_delta(last, "停止后旧事件");
        assert!(self.job.is_none() && token.check().is_err());
        assert!(!self.conversation.session.busy && self.conversation.text.is_empty());
        // Completing one task and starting the next must not cancel a
        // conversation already in progress (including queued follow-ups).
        self.begin_job();
        let (continuing, _) = self.begin_conversation("继续解释一下");
        self.complete(Ok("合成任务已完成".into()));
        assert!(self.job.is_none() && self.conversation.session.busy);
        self.cancel_execution();
        self.begin_job();
        let next_token = self.job.as_ref().unwrap().cancel.clone();
        self.conversation_delta(continuing, "跨任务回答");
        self.finish_conversation(
            continuing,
            Ok(("跨任务回答".into(), crate::services::model::Usage::default())),
        );
        assert!(self.job.is_some() && next_token.check().is_ok());
        // Real Speech events must pass the addressing gate before touching
        // playback or execution. Partials don't renew or authorize devices.
        self.mic_on = true;
        self.attention.open(self.attention_clock.elapsed());
        self.resume_voice = Some(Instant::now());
        self.tx
            .send(Event::Speech(self.mic, vec!["今天晚上吃什么".into()], false))
            .unwrap();
        self.tick();
        assert!(self.resume_voice.is_some() && self.utterance.is_none());
        assert!(self.job.is_some() && next_token.check().is_ok());
        self.tx
            .send(Event::Speech(self.mic, vec!["小奥".into()], false))
            .unwrap();
        self.tick();
        assert!(self.resume_voice.is_some() && self.utterance.is_none());
        assert!(!self.input_router.busy() && next_token.check_write().is_ok());
        self.tx
            .send(Event::Speech(self.mic, vec!["小奥".into()], true))
            .unwrap();
        self.tick();
        assert!(self.resume_voice.is_none() && self.utterance.is_none());
        assert!(self.job.is_some() && next_token.check().is_ok());
        self.resume_voice = Some(Instant::now());
        self.tx
            .send(Event::Speech(self.mic, vec!["小奥，改成".into()], false))
            .unwrap();
        self.tick();
        assert!(self.resume_voice.is_some() && self.input_router.partial() == Some("改成"));
        assert!(next_token.check_write().is_ok());
        self.tx
            .send(Event::Speech(self.mic, vec!["小奥，别念了".into()], true))
            .unwrap();
        self.tick();
        assert!(!self.input_router.busy() && next_token.check_write().is_ok());
        self.resume_voice = Some(Instant::now());
        self.submit("别读了".into());
        assert!(self.resume_voice.is_none());
        assert!(self.job.is_some() && next_token.check().is_ok());
        self.mic_on = false;
        self.stop();
        self.begin_job();
        let checkpoint_revision = self.session.revision;
        let checkpoint_scope = self.job.as_ref().unwrap().cancel.scoped();
        let (reply, receipt) = mpsc::channel();
        self.tx
            .send(Event::SessionCheckpoint(
                checkpoint_revision,
                checkpoint_scope.clone(),
                reply,
            ))
            .unwrap();
        self.tick();
        assert!(receipt.recv_timeout(std::time::Duration::from_secs(1)).unwrap().is_ok());
        checkpoint_scope.stop();
        let (reply, receipt) = mpsc::channel();
        self.tx
            .send(Event::SessionCheckpoint(checkpoint_revision, checkpoint_scope, reply))
            .unwrap();
        self.tick();
        assert!(
            receipt
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap()
                .is_err()
        );
        self.cancel_execution();
        println!(
            "checkpoint check: main-thread acknowledgement and canceled-request fencing verified without model or desktop tools"
        );
        println!(
            "duplex check: dialogue/task isolation, interleaved activity, addressed speech, local progress, generation fencing and stop verified"
        );
    }
}
