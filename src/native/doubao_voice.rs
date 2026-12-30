// [INPUT]: 豆包音频事件与工具调用。
// [OUTPUT]: 预览增量听写，核对最终转写后委派桌面任务。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// 豆包端到端实时语音（Seeduplex）在桌面端的接入层：
// 麦克风采集与回声消除在 voice::listen_doubao，网络会话在 realtime::doubao，
// 这里把会话事件接到现有 UI / 任务执行器上，并用函数调用让语音模型驱动电脑操作。
use super::*;
use crate::realtime::doubao::{self, TOOL_NAME, VoiceEvent};

pub(super) struct PendingTool {
    call_id: Option<String>,
    turn: u64,
    instruction: String,
    started: Instant,
    task: Option<crate::desktop::coordinator::TaskId>,
}

#[derive(Clone, Copy, serde::Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum VoiceRoute {
    Desktop,
    Chat,
}

fn parse_voice_route(raw: &str) -> Result<VoiceRoute, String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Choice {
        route: VoiceRoute,
    }
    serde_json::from_str::<Choice>(raw.trim())
        .map(|choice| choice.route)
        .map_err(|_| "模型没有返回有效的语音分流结果".to_owned())
}

#[derive(Default)]
pub(super) struct VoiceRouting {
    turn: u64,
    reviewed: bool,
    request: Option<tokio::task::AbortHandle>,
    buffered: Vec<VoiceEvent>,
    samples: usize,
}

impl VoiceRouting {
    fn reset(&mut self) {
        if let Some(request) = self.request.take() {
            request.abort();
        }
        self.turn += 1;
        self.reviewed = false;
        self.buffered.clear();
        self.samples = 0;
    }
}

// 语音事件诊断日志（Console.app / log stream 可查）。打断、断开这类瞬态
// 现象没有持久 UI 痕迹，排查时需要知道服务端到底发了哪些事件。
unsafe extern "C" {
    fn NSLog(format: Obj, ...);
}

fn voice_log(event: &str, detail: &str) {
    let text = format!("[doubao] {event} {detail}");
    let Ok(line) = std::ffi::CString::new(text) else {
        return;
    };
    unsafe {
        let s: Obj = msg_send![class!(NSString), stringWithUTF8String: line.as_ptr()];
        let fmt: Obj = msg_send![class!(NSString),
            stringWithUTF8String: b"%@\n".as_ptr().cast::<std::ffi::c_char>()];
        NSLog(fmt, s);
    }
}

#[derive(Default)]
pub(super) enum VoiceTurn {
    #[default]
    Closed,
    Listening(Option<DeferredCall>, String),
    Transcribed {
        text: String,
        local_result: Option<LocalVoiceResult>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum LocalVoiceResult {
    Finished(String),
}

pub(super) struct DeferredCall {
    id: String,
    instruction: String,
}

fn same_utterance(transcript: &str, instruction: &str) -> bool {
    fn normalized(value: &str) -> String {
        value
            .trim()
            .trim_end_matches(['。', '！', '!', '？', '?'])
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| match c {
                '，' => ',',
                '：' => ':',
                '；' => ';',
                _ => c.to_ascii_lowercase(),
            })
            .collect()
    }
    normalized(transcript) == normalized(instruction)
}

fn tool_instruction(arguments: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(arguments).ok()?["instruction"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl VoiceTurn {
    fn defer_or_match(
        &mut self,
        call: DeferredCall,
    ) -> Option<Result<(String, Option<LocalVoiceResult>), &'static str>> {
        match self {
            Self::Listening(pending, _) if pending.is_none() => {
                *pending = Some(call);
                None
            }
            Self::Transcribed { text, .. } if !same_utterance(text, &call.instruction) => {
                Some(Err("桌面指令与本轮语音转写不一致，未执行。请让用户重新说一遍。"))
            }
            Self::Transcribed { .. } => {
                let Self::Transcribed { text, local_result } = std::mem::take(self) else {
                    unreachable!();
                };
                Some(Ok((text, local_result)))
            }
            _ => Some(Err("没有新的可核对语音指令，未执行。")),
        }
    }

    fn close(&mut self) -> Option<DeferredCall> {
        match std::mem::take(self) {
            Self::Listening(pending, _) => pending,
            _ => None,
        }
    }
}

impl App {
    // 当前麦克风会话就是豆包全双工（而不是系统听写）。
    pub(super) fn doubao_live(&self) -> bool {
        self.voice.as_ref().is_some_and(|v| v.is_doubao())
    }
    pub(super) fn doubao_client(&self) -> Option<std::sync::Arc<doubao::Client>> {
        self.voice.as_ref().and_then(|v| v.doubao_client())
    }
    pub(super) unsafe fn doubao_reset(&mut self) {
        self.doubao_ready = false;
        self.doubao_text.clear();
        self.doubao_tool = None;
        self.doubao_turn = VoiceTurn::Closed;
        self.voice_routing.reset();
        // 解绑并释放对输入引擎的引用（会话拆除，播放器回到独立状态）。
        self.doubao_player.unbind();
    }
    pub(super) unsafe fn doubao_event(&mut self, event: VoiceEvent) {
        // A spontaneous reply can arrive without a tool call. Hold its text
        // and audio until the execution model classifies the actual user turn.
        if matches!(
            &event,
            VoiceEvent::ReplyText(_)
                | VoiceEvent::ReplyTextDone(_)
                | VoiceEvent::Audio { .. }
                | VoiceEvent::ResponseDone
        ) && matches!(&self.doubao_turn, VoiceTurn::Transcribed { local_result: None, .. })
            && !self.voice_routing.reviewed
        {
            self.review_doubao_turn();
            if let VoiceEvent::Audio { samples, .. } = &event {
                self.voice_routing.samples += samples.len();
            }
            if self.voice_routing.samples > 24_000 * 30 || self.voice_routing.buffered.len() >= 4096 {
                self.voice_route_decision(
                    self.voice_routing.turn,
                    self.session.revision,
                    Err("等待语音分流时回复超过缓冲上限".into()),
                );
            } else {
                self.voice_routing.buffered.push(event);
            }
            return;
        }
        match event {
            VoiceEvent::Connected { session_id: _ } => {
                self.doubao_ready = true;
                self.last_input = Instant::now();
                self.doubao_text.clear();
                set(self.status, "豆包实时语音已连接 · 直接说话即可对话或操作电脑");
            }
            VoiceEvent::UserStarted => {
                self.doubao_close_turn();
                self.voice_routing.reset();
                self.doubao_text.clear();
                let timing = crate::diagnostics::performance::Span::new("doubao");
                timing.record("user_started", serde_json::json!({"turn":self.voice_routing.turn}));
                self.voice_timing = Some(timing);
                self.doubao_turn = VoiceTurn::Listening(None, String::new());
                // 用户开口：立刻停掉本地尚未播完的旧音频（模型侧也会自动打断）。
                self.doubao_player.stop();
                self.last_input = Instant::now();
                voice_log("user-started", "服务端检测到说话（含回声误判可能）");
                set(self.status, "正在听 · 可以直接说话打断");
            }
            VoiceEvent::UserPartial(delta) => {
                if let VoiceTurn::Listening(_, preview) = &mut self.doubao_turn {
                    preview.push_str(&delta);
                }
            }
            VoiceEvent::UserDone(text) => {
                self.last_input = Instant::now();
                if !matches!(self.doubao_turn, VoiceTurn::Listening(..)) {
                    return;
                }
                if let Some(t) = &self.voice_timing {
                    t.record("transcript_commit", serde_json::json!({"turn":self.voice_routing.turn}));
                }
                let pending = self.doubao_turn.close();
                let shown: String = text.chars().take(60).collect();
                self.session.journal().record(
                    self.job.as_ref().map(|job| job.task_id.get()),
                    crate::conversation::session::events::Fact::Input {
                        source: "doubao".into(),
                        text: text.clone(),
                    },
                );
                self.add("你", &text);
                set(self.status, &format!("已听到：{shown}"));
                let local_result = self.doubao_local_control(&text).map(LocalVoiceResult::Finished);
                self.doubao_turn = VoiceTurn::Transcribed { text, local_result };
                if let Some(call) = pending {
                    self.doubao_match_call(call);
                }
            }
            VoiceEvent::ReplyText(delta) => {
                if !self.doubao_waiting_for_desktop_result() {
                    self.doubao_text.push_str(&delta);
                }
            }
            VoiceEvent::ReplyTextDone(text) => {
                if self.doubao_waiting_for_desktop_result() {
                    self.doubao_text.clear();
                    return;
                }
                let answer = if text.trim().is_empty() {
                    std::mem::take(&mut self.doubao_text)
                } else {
                    self.doubao_text.clear();
                    text
                };
                if !answer.trim().is_empty() {
                    if self.doubao_tool.is_none()
                        && let VoiceTurn::Transcribed {
                            text: question,
                            local_result: None,
                        } = &self.doubao_turn
                    {
                        self.session.remember(question, answer.trim());
                    }
                    self.add("Oriwake · 语音", answer.trim());
                    // 桌面任务进行中时，last_reply 留给本机执行结果回传给模型，
                    // 不被模型自己的过渡话术覆盖。
                    if self.doubao_tool.is_none() {
                        self.last_reply = Some(answer);
                    }
                }
            }
            VoiceEvent::AudioStarted => {}
            VoiceEvent::Audio { samples, rate } => {
                if !self.doubao_waiting_for_desktop_result() {
                    self.doubao_player.push(&samples, rate as i32);
                }
            }
            VoiceEvent::AudioDone => {}
            VoiceEvent::Canceled => {
                voice_log("response-canceled", "服务端取消了当前回复");
                self.doubao_player.stop();
            }
            VoiceEvent::ResponseDone => {
                // A completed desktop response may arrive while the next
                // turn is still listening or waiting for its tool call.
                if matches!(self.doubao_turn, VoiceTurn::Transcribed { local_result: None, .. }) {
                    self.doubao_close_turn();
                }
                self.doubao_text.clear();
                if self.job.is_none()
                    && self.suspended.is_none()
                    && !self.session.busy
                    && !self.conversation.session.busy
                    && self.doubao_tool.is_none()
                {
                    set(self.status, "正在听 · 直接说话就能继续对话或操作电脑");
                }
            }
            VoiceEvent::FunctionCall {
                call_id,
                name,
                arguments,
            } => self.doubao_tool_call(call_id, name, arguments),
            VoiceEvent::Error(msg) => {
                voice_log("error", &msg);
                set(self.status, &msg);
            }
            VoiceEvent::Closed(reason) => {
                // 会话断开：保留当前对话记录，关闭麦克风，避免静默失败。
                voice_log("closed", &reason);
                self.mic += 1;
                self.voice = None;
                self.mic_on = false;
                self.doubao_reset();
                self.save_unfinished();
                set(self.status, &format!("豆包语音已断开 · {reason}"));
            }
        }
    }

    unsafe fn review_doubao_turn(&mut self) {
        if self.voice_routing.request.is_some() {
            return;
        }
        let VoiceTurn::Transcribed {
            text,
            local_result: None,
        } = &self.doubao_turn
        else {
            return;
        };
        let input = serde_json::json!({"本轮原话": text, "近期对话": self.session.recent(2)}).to_string();
        let profile = self.profile.clone();
        let tx = self.tx.clone();
        let revision = self.session.revision;
        let turn = self.voice_routing.turn;
        set(self.status, "豆包 · 正在判断是否需要操作电脑");
        self.voice_routing.request = Some(crate::services::model::spawn(async move {
            let result = tokio::time::timeout(std::time::Duration::from_secs(3), profile.answer(
                "判断用户本轮是在委托电脑智能体执行任务或继续操作，还是只需语音聊天。结合近期对话理解指代，只有本轮原话可以授权任务。知识咨询、假设和询问操作方法属于 chat；要求实际查询、打开或修改属于 desktop。不确定选 chat。仅输出 JSON，route 取 desktop 或 chat。",
                &input)).await.map_err(|_| "等待执行模型分流超时".to_owned())
                .and_then(|answer| answer).and_then(|(raw, _)| parse_voice_route(&raw));
            let _ = tx.send(Event::DoubaoRoute(turn, revision, result));
        }));
    }

    pub(super) unsafe fn voice_route_decision(&mut self, turn: u64, revision: u64, result: Result<VoiceRoute, String>) {
        if self.voice_routing.turn != turn || self.voice_routing.request.is_none() {
            return;
        }
        let buffered = std::mem::take(&mut self.voice_routing.buffered);
        self.voice_routing.request = None;
        self.voice_routing.samples = 0;
        self.voice_routing.reviewed = true;
        if self.session.revision != revision {
            self.doubao_turn = VoiceTurn::Closed;
            return;
        }
        let VoiceTurn::Transcribed {
            text,
            local_result: None,
        } = &self.doubao_turn
        else {
            return;
        };
        let instruction = text.clone();
        if let Some(t) = &self.voice_timing {
            t.record("voice_route", serde_json::json!({"ok":result.is_ok()}));
        }
        let action = match &result {
            Ok(VoiceRoute::Chat) => "chat",
            Ok(VoiceRoute::Desktop) => "desktop",
            Err(_) => "error",
        };
        self.session.journal().record(
            None,
            crate::conversation::session::events::Fact::Route {
                action: format!("doubao_{action}"),
                text: instruction.clone(),
            },
        );
        match result {
            Ok(VoiceRoute::Chat) => {
                for event in buffered {
                    self.doubao_event(event);
                }
            }
            Ok(VoiceRoute::Desktop) => {
                if let Some(client) = self.doubao_client() {
                    client.cancel();
                }
                self.doubao_player.stop();
                self.doubao_turn = VoiceTurn::Closed;
                self.doubao_text.clear();
                self.doubao_start_task(instruction, None);
            }
            Err(reason) => {
                // The voice service remains usable if the execution model is
                // unavailable. Keep its chat reply, and expose the routing error.
                for event in buffered {
                    self.doubao_event(event);
                }
                self.add("语音分流", &format!("本轮未能核对桌面任务：{reason}"));
            }
        }
    }

    fn doubao_waiting_for_desktop_result(&self) -> bool {
        let task = match &self.doubao_turn {
            VoiceTurn::Closed => self.doubao_tool.as_ref().and_then(|pending| pending.task),
            _ => None,
        };
        self.job.as_ref().is_some_and(|job| task == Some(job.task_id))
    }

    unsafe fn doubao_local_control(&mut self, transcript: &str) -> Option<String> {
        use crate::conversation::intent::Act;
        let act = crate::conversation::intent::classify(transcript);
        let active = self.job.is_some() || self.suspended.is_some();
        if active
            && !input_router::directed_speech(transcript)
            && !(self.approval_pending() && crate::desktop::approval::is_confirmation(transcript))
        {
            return Some("未收到明确指令，当前任务继续。".into());
        }
        if matches!(act, Act::Stop) {
            self.stop_task();
        } else if active && matches!(act, Act::Pause | Act::Resume) {
            self.route_input_from(transcript.to_owned(), true, "doubao");
            if matches!(act, Act::Pause) {
                let status = text(self.status);
                self.doubao_return_pending(&status);
            }
        } else if self.approval_pending() && crate::desktop::approval::is_confirmation(transcript) {
            self.route_input_from(transcript.to_owned(), true, "doubao");
        } else if active {
            self.route_input_from(transcript.to_owned(), true, "doubao");
            return Some("已收到本轮输入，正在结合当前任务判断。尚未执行新的桌面操作。".into());
        } else {
            return None;
        }
        Some(text(self.status))
    }

    unsafe fn doubao_reply(&self, call_id: &str, output: &str) {
        if let Some(client) = self.doubao_client() {
            client.tool_result(call_id, output);
        }
    }

    unsafe fn doubao_close_turn(&mut self) {
        if let Some(call) = self.doubao_turn.close() {
            self.doubao_reply(&call.id, "未取得本轮完整语音转写，未执行。");
        }
    }

    unsafe fn doubao_tool_call(&mut self, call_id: String, name: String, arguments: String) {
        if call_id.is_empty()
            || self
                .doubao_tool
                .as_ref()
                .is_some_and(|tool| tool.call_id.as_deref() == Some(call_id.as_str()))
            || matches!(&self.doubao_turn, VoiceTurn::Listening(Some(call), _) if call.id == call_id)
        {
            return;
        }
        if name != TOOL_NAME {
            self.doubao_reply(&call_id, &format!("未注册的工具：{name}"));
            return;
        }
        // On an explicit transcript the function is a request for the result.
        // Its arguments cannot replace or extend the recognized instruction.
        let instruction = tool_instruction(&arguments).unwrap_or_default();
        if let Some(pending) = &mut self.doubao_tool
            && pending.call_id.is_none()
            && pending.turn == self.voice_routing.turn
            && same_utterance(&pending.instruction, &instruction)
        {
            pending.call_id = Some(call_id);
            return;
        }
        self.doubao_match_call(DeferredCall {
            id: call_id,
            instruction,
        });
    }

    unsafe fn doubao_match_call(&mut self, call: DeferredCall) {
        let call_id = call.id.clone();
        let Some(result) = self.doubao_turn.defer_or_match(call) else {
            return;
        };
        let (instruction, local_result) = match result {
            Ok(matched) => matched,
            Err(reason) => {
                if matches!(self.doubao_turn, VoiceTurn::Transcribed { local_result: None, .. })
                    && !self.voice_routing.reviewed
                {
                    self.review_doubao_turn();
                    self.doubao_reply(&call_id, "工具参数未通过核对。本机正在独立判断本轮语音，请等待结果。");
                } else {
                    self.doubao_reply(&call_id, reason);
                }
                return;
            }
        };
        if let Some(result) = local_result {
            match result {
                LocalVoiceResult::Finished(output) => self.doubao_reply(&call_id, &output),
            }
            return;
        }
        self.voice_routing.reset();
        self.doubao_start_task(instruction, Some(call_id));
    }

    unsafe fn doubao_start_task(&mut self, instruction: String, call_id: Option<String>) {
        if self.doubao_tool.is_some()
            || self.job.is_some()
            || (self.suspended.is_some() && !self.approval_pending())
            || self.session.busy
            || self.conversation.session.busy
        {
            let status = "当前任务仍在处理。可以说停止或直接更正当前目标。";
            if let Some(id) = call_id {
                self.doubao_reply(&id, status);
            } else {
                self.add("语音分流", status);
            }
            return;
        }
        self.last_input = Instant::now();
        self.doubao_tool = Some(PendingTool {
            call_id,
            turn: self.voice_routing.turn,
            instruction: instruction.clone(),
            started: Instant::now(),
            task: None,
        });
        self.last_reply = None;
        self.last_utterance = None;
        set(self.status, &format!("豆包正在操作电脑：{instruction}"));
        // The voice model selects the desktop tool. The local agent owns
        // semantic planning and tool selection from the verified transcript.
        self.route_new_request(&instruction);
        if let Some(t) = self.voice_timing.take() {
            t.record(
                "start",
                serde_json::json!({"task_id":self.job.as_ref().map(|j|j.task_id.get())}),
            );
        }
        if let Some(pending) = &mut self.doubao_tool {
            pending.task = self.job.as_ref().map(|job| job.task_id);
        }
        // 同步完成的分支（停止、本地答复等）立即回传；异步任务在完成回调里回传。
        if self.doubao_tool.is_some()
            && self.job.is_none()
            && self.suspended.is_none()
            && !self.session.busy
            && !self.conversation.session.busy
        {
            self.doubao_complete_tool();
        }
    }

    // 把本机任务结果回传给豆包，触发它继续说话；没有待回传调用时为空操作。
    pub(super) unsafe fn doubao_complete_tool(&mut self) {
        if self.job.is_some() || !self.doubao_tool.as_ref().is_some_and(|pending| pending.task.is_none()) {
            return;
        }
        let output = self
            .last_reply
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let status = text(self.status);
                (!status.trim().is_empty()).then_some(status)
            })
            .unwrap_or_else(|| "未收到可核实的操作结果。".into());
        self.doubao_return_pending(&output);
    }

    pub(super) fn doubao_owns_job(&self, task: crate::desktop::coordinator::TaskId) -> bool {
        self.doubao_tool
            .as_ref()
            .is_some_and(|pending| pending.task == Some(task))
    }

    pub(super) unsafe fn doubao_finish_job(&mut self, task: crate::desktop::coordinator::TaskId, output: &str) {
        if self
            .doubao_tool
            .as_ref()
            .is_some_and(|pending| pending.task == Some(task))
        {
            self.doubao_return_pending(output);
        }
    }

    pub(super) unsafe fn doubao_return_pending(&mut self, output: &str) {
        if let Some(pending) = self.doubao_tool.take() {
            if let Some(id) = pending.call_id {
                self.doubao_reply(&id, output);
            } else if let Some(client) = self.doubao_client() {
                client.speak_receipt(output);
            }
        }
    }

    pub(super) unsafe fn doubao_tick(&mut self) {
        self.doubao_player.poll();
        if let Some(pending) = &self.doubao_tool
            && pending.started.elapsed().as_secs() >= 120
        {
            self.doubao_return_pending("桌面任务已运行超过 120 秒，当前尚无最终结果。可询问进度或说停止。");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_route_accepts_only_declared_choices() {
        assert_eq!(
            parse_voice_route(r#"{"route":"desktop"}"#).unwrap(),
            VoiceRoute::Desktop
        );
        assert_eq!(parse_voice_route(r#"{"route":"chat"}"#).unwrap(), VoiceRoute::Chat);
        assert!(parse_voice_route(r#"{"route":"desktop","instruction":"打开别的应用"}"#).is_err());
        assert!(parse_voice_route("desktop").is_err());
    }

    fn call(id: &str, instruction: &str) -> DeferredCall {
        DeferredCall {
            id: id.into(),
            instruction: instruction.into(),
        }
    }

    #[test]
    fn tool_call_requires_the_final_transcript_even_for_desktop_commands() {
        let transcript = "你好，打开电脑浏览器。";
        let mut turn = VoiceTurn::Transcribed {
            text: transcript.into(),
            local_result: None,
        };
        assert!(matches!(
            turn.defer_or_match(call("open", "打开默认浏览器")),
            Some(Err(_))
        ));
        assert_eq!(
            turn.defer_or_match(call("exact", transcript)),
            Some(Ok((transcript.into(), None)))
        );
        assert!(matches!(turn.defer_or_match(call("retry", transcript)), Some(Err(_))));
    }

    #[test]
    fn tool_call_accepts_contextual_request_without_local_task_keywords() {
        let transcript = "把刚才说的那件事在这里办完。";
        let mut turn = VoiceTurn::Transcribed {
            text: transcript.into(),
            local_result: None,
        };
        assert_eq!(
            turn.defer_or_match(call("contextual", transcript)),
            Some(Ok((transcript.into(), None)))
        );
    }

    #[test]
    fn old_tool_arguments_cannot_replace_current_speech() {
        let mut turn = VoiceTurn::Listening(None, String::new());
        assert!(turn.defer_or_match(call("old", "生成一份 PPT")).is_none());
        let pending = turn.close().unwrap();
        turn = VoiceTurn::Transcribed {
            text: "可以买这个吗？".into(),
            local_result: None,
        };
        assert!(matches!(turn.defer_or_match(pending), Some(Err(_))));
        assert!(turn.close().is_none());
    }

    #[test]
    fn one_voice_turn_dispatches_the_full_transcript_at_most_once() {
        let mut turn = VoiceTurn::Listening(None, String::new());
        assert!(
            turn.defer_or_match(call("ppt", "把这份资料整理成ppt,共 5 页。"))
                .is_none()
        );
        let pending = turn.close().unwrap();
        let transcript = "把这份资料整理成 PPT，共5页";
        turn = VoiceTurn::Transcribed {
            text: transcript.into(),
            local_result: None,
        };
        assert_eq!(turn.defer_or_match(pending), Some(Ok((transcript.into(), None))));
        assert!(matches!(
            turn.defer_or_match(call("duplicate", transcript)),
            Some(Err(_))
        ));
        assert!(!same_utterance(transcript, "把这份资料整理成 PPT，共6页"));
        assert!(!same_utterance("输入 1.5", "输入 15"));
    }

    #[test]
    fn handled_stop_returns_its_result_without_authorizing_another_dispatch() {
        let mut turn = VoiceTurn::Transcribed {
            text: "别做了".into(),
            local_result: Some(LocalVoiceResult::Finished("已停止任务".into())),
        };
        assert_eq!(
            crate::conversation::intent::classify("别做了。"),
            crate::conversation::intent::Act::Stop
        );
        assert_eq!(
            turn.defer_or_match(call("stop", "别做了！")),
            Some(Ok((
                "别做了".into(),
                Some(LocalVoiceResult::Finished("已停止任务".into()))
            ))),
        );
        assert!(tool_instruction("{\"task\":\"打开 PowerPoint\"}").is_none());
        assert!(tool_instruction("打开 PowerPoint").is_none());
    }
}
