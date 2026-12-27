// 豆包端到端实时语音（Seeduplex）在桌面端的接入层：
// 麦克风采集与回声消除在 voice::listen_doubao，网络会话在 realtime::doubao，
// 这里把会话事件接到现有 UI / 任务执行器上，并用函数调用让语音模型驱动电脑操作。
use super::*;
use crate::realtime::doubao::{self, TOOL_NAME, VoiceEvent};
use crate::task::{Op, Plan};

pub(super) struct PendingTool {
    call_id: String,
    started: Instant,
    task: Option<crate::coordinator::TaskId>,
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
    Listening(Option<DeferredCall>),
    Transcribed {
        text: String,
        local_result: Option<LocalVoiceResult>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum LocalVoiceResult {
    Running(crate::coordinator::TaskId),
    Finished(String),
}

fn explicit_desktop_request(transcript: &str) -> bool {
    matches!(
        crate::intent::classify(transcript),
        crate::intent::Act::Task(_)
    )
}

// Cloud tool calls can arrive late or never arrive. Only unambiguous
// desktop requests may enter the regular input router on final ASR.
fn route_desktop_transcript(text: &str) -> bool {
    explicit_desktop_request(text)
        && !text.trim().ends_with(['?', '？'])
        && !["不要", "不用", "别", "禁止", "不想", "不需要", "假如", "如果", "举例", "教我"]
            .iter().any(|word| text.contains(word))
}

fn local_voice_plan(transcript: &str) -> Option<Plan> {
    if !explicit_desktop_request(transcript)
        || crate::navigation::scoped_lookup(transcript)
        || crate::research::search_answer(transcript).is_some()
        || crate::research::digest_intent(transcript).is_some()
        || crate::presentation::requested(transcript)
    {
        return None;
    }
    let plan = Plan::local(transcript).ok()?;
    if plan.last().op == Op::Baidu {
        let query = plan.last().text.as_deref().unwrap_or_default();
        let tail = if query.is_empty() {
            crate::navigation::next_clause(transcript).1
        } else {
            transcript.rsplit_once(query)?.1
        };
        // A search may be the first clause of a longer task. Do not replace
        // the rest of the user's request with a single navigation action.
        if !tail
            .trim_matches(|c: char| c.is_whitespace() || "。！!，,；;呢吧呀啊哦".contains(c))
            .is_empty()
        {
            return None;
        }
    }
    Some(plan)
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
            Self::Listening(pending) if pending.is_none() => {
                *pending = Some(call);
                None
            }
            Self::Transcribed {
                text,
                local_result: None,
            } if !explicit_desktop_request(text) && !same_utterance(text, &call.instruction) => {
                Some(Err(
                    "桌面指令与本轮语音转写不一致，未执行。请让用户重新说一遍。",
                ))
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
            Self::Listening(pending) => pending,
            _ => None,
        }
    }
}

impl App {
    pub(super) fn doubao_requested(&self) -> bool {
        self.settings.doubao_enabled() && doubao::stored_key().is_some()
    }
    // 当前麦克风会话就是豆包全双工（而不是本地听写）。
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
        // 解绑并释放对输入引擎的引用（会话拆除，播放器回到独立状态）。
        self.doubao_player.unbind();
    }
    pub(super) unsafe fn doubao_event(&mut self, event: VoiceEvent) {
        match event {
            VoiceEvent::Connected { session_id: _ } => {
                self.doubao_ready = true;
                self.last_input = Instant::now();
                self.doubao_text.clear();
                set(
                    self.status,
                    "豆包实时语音已连接 · 直接说话即可对话或操作电脑",
                );
            }
            VoiceEvent::UserStarted => {
                self.doubao_close_turn();
                self.doubao_turn = VoiceTurn::Listening(None);
                // 用户开口：立刻停掉本地尚未播完的旧音频（模型侧也会自动打断）。
                self.doubao_player.stop();
                self.last_input = Instant::now();
                voice_log("user-started", "服务端检测到说话（含回声误判可能）");
                set(self.status, "正在听 · 可以直接说话打断");
            }
            VoiceEvent::UserPartial(_) => {}
            VoiceEvent::UserDone(text) => {
                self.last_input = Instant::now();
                if !matches!(self.doubao_turn, VoiceTurn::Listening(_)) {
                    return;
                }
                let pending = self.doubao_turn.close();
                let shown: String = text.chars().take(60).collect();
                self.add("你", &text);
                set(self.status, &format!("已听到：{shown}"));
                let local_result = self
                    .doubao_local_control(&text)
                    .map(LocalVoiceResult::Finished)
                    .or_else(|| self.doubao_local_task(&text));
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
                    self.add("WaLi · 语音", answer.trim());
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
                if matches!(
                    self.doubao_turn,
                    VoiceTurn::Transcribed {
                        local_result: None,
                        ..
                    }
                ) {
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

    fn doubao_waiting_for_desktop_result(&self) -> bool {
        let task = match &self.doubao_turn {
            VoiceTurn::Transcribed {
                local_result: Some(LocalVoiceResult::Running(task)),
                ..
            } => Some(*task),
            VoiceTurn::Closed => self.doubao_tool.as_ref().and_then(|pending| pending.task),
            _ => None,
        };
        self.job
            .as_ref()
            .is_some_and(|job| task == Some(job.task_id))
    }

    unsafe fn doubao_local_task(&mut self, transcript: &str) -> Option<LocalVoiceResult> {
        if let Some(goal) = self.job.as_ref().and_then(|job| job.goal.as_ref())
            && crate::research::search_answer(goal).is_some()
            && crate::research::search_answer_follow_up(
                transcript,
                &[(goal.clone(), String::new())],
            )
            .is_some()
        {
            return Some(LocalVoiceResult::Finished(
                "正在读取刚才的搜索结果，核实后会直接告诉你。".into(),
            ));
        }
        if crate::research::conversion_tool(transcript).is_some()
            && self.job.as_ref().and_then(|job| job.goal.as_deref())
                .is_some_and(|goal| crate::research::search_answer(goal).is_some())
        {
            self.route_input(transcript.to_owned(), true);
            return Some(LocalVoiceResult::Finished(text(self.status)));
        }
        let browser_answer = self.browser_answer(transcript).is_some();
        let plan = (!browser_answer).then(|| {
            self.previous_search_export_plan(transcript)
                .or_else(|| local_voice_plan(transcript))
        }).flatten();
        let route = !browser_answer && plan.is_none();
        if route && (!route_desktop_transcript(transcript) || self.demo.active
            || self.doubao_tool.is_some() || self.approval_pending()
            || self.conversation.session.busy || self.job.is_some() || self.suspended.is_some())
        {
            return None;
        }
        // Existing work keeps ownership of the desktop. Stop and correction
        // still go through the local control path first.
        if self.job.is_some() || self.suspended.is_some() || self.session.busy {
            return Some(LocalVoiceResult::Finished(
                "当前桌面任务仍在处理，未执行新指令。可以先说停止，或更正正在执行的任务。".into(),
            ));
        }
        self.last_utterance = None;
        self.start = Instant::now();
        if let Some(plan) = plan {
            self.start_user_plan(transcript, plan);
        } else if route {
            self.route_input(transcript.to_owned(), true);
        } else {
            self.start_agent(transcript);
        }
        match self.job.as_ref() {
            Some(job) => Some(LocalVoiceResult::Running(job.task_id)),
            None => Some(LocalVoiceResult::Finished(text(self.status))),
        }
    }

    unsafe fn doubao_local_control(&mut self, transcript: &str) -> Option<String> {
        use crate::intent::Act;
        let act = crate::intent::classify(transcript);
        let active = self.job.is_some() || self.suspended.is_some();
        let correction = matches!(&act, Act::Correction(rest) if !rest.is_empty())
            || ["改成", "改为", "换成"]
                .iter()
                .any(|prefix| transcript.trim_start().starts_with(prefix));
        if matches!(act, Act::Stop) {
            self.stop_task();
        } else if active && matches!(act, Act::Pause | Act::Resume) {
            self.route_input(transcript.to_owned(), true);
            if matches!(act, Act::Pause) {
                let status = text(self.status);
                self.doubao_return_pending(&status);
            }
        } else if active && correction {
            if self
                .job
                .as_ref()
                .is_some_and(|job| job.supplement(transcript))
            {
                self.session.clear_queue();
                set(self.status, "已收到更正 · 正在取消旧计划并重新规划");
            } else if matches!(act, Act::Correction(_)) {
                self.last_utterance = None;
                self.route_input(transcript.to_owned(), true);
            } else {
                return None;
            }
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
                .is_some_and(|tool| tool.call_id == call_id)
            || matches!(&self.doubao_turn, VoiceTurn::Listening(Some(call)) if call.id == call_id)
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
            Err(reason) => return self.doubao_reply(&call_id, reason),
        };
        if let Some(result) = local_result {
            match result {
                LocalVoiceResult::Finished(output) => self.doubao_reply(&call_id, &output),
                LocalVoiceResult::Running(task) => {
                    self.doubao_tool = Some(PendingTool {
                        call_id,
                        started: Instant::now(),
                        task: Some(task),
                    });
                }
            }
            return;
        }
        if self.doubao_tool.is_some()
            || self.job.is_some()
            || (self.suspended.is_some() && !self.approval_pending())
            || self.session.busy
            || self.conversation.session.busy
        {
            self.doubao_reply(&call_id, "当前任务仍在处理。可以说停止或直接更正当前目标。");
            return;
        }
        self.last_input = Instant::now();
        self.doubao_tool = Some(PendingTool {
            call_id,
            started: Instant::now(),
            task: None,
        });
        self.last_reply = None;
        self.last_utterance = None;
        set(self.status, &format!("豆包正在操作电脑：{instruction}"));
        // 与本地语音同一套路由：桌面任务、即时问答、停止/继续都能复用。
        // 用户原话已由转写记录过，这里不再重复写入一行「你」。
        self.route_input(instruction, true);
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
        if self.job.is_some()
            || !self
                .doubao_tool
                .as_ref()
                .is_some_and(|pending| pending.task.is_none())
        {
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

    pub(super) fn doubao_owns_job(&self, task: crate::coordinator::TaskId) -> bool {
        self.doubao_tool
            .as_ref()
            .is_some_and(|pending| pending.task == Some(task))
            || matches!(
                &self.doubao_turn,
                VoiceTurn::Transcribed { local_result: Some(LocalVoiceResult::Running(id)), .. }
                    if *id == task
            )
    }

    pub(super) unsafe fn doubao_finish_job(
        &mut self,
        task: crate::coordinator::TaskId,
        output: &str,
    ) {
        if self
            .doubao_tool
            .as_ref()
            .is_some_and(|pending| pending.task == Some(task))
        {
            self.doubao_return_pending(output);
        }
        if let VoiceTurn::Transcribed { local_result, .. } = &mut self.doubao_turn
            && matches!(local_result, Some(LocalVoiceResult::Running(id)) if *id == task)
        {
            *local_result = Some(LocalVoiceResult::Finished(output.into()));
        }
    }

    pub(super) unsafe fn doubao_return_pending(&mut self, output: &str) {
        if let Some(pending) = self.doubao_tool.take() {
            self.doubao_reply(&pending.call_id, output);
        }
    }

    pub(super) unsafe fn doubao_tick(&mut self) {
        self.doubao_player.poll();
        if let Some(pending) = &self.doubao_tool
            && pending.started.elapsed().as_secs() >= 120
        {
            self.doubao_return_pending(
                "桌面任务已运行超过 120 秒，当前尚无最终结果。可询问进度或说停止。",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, instruction: &str) -> DeferredCall {
        DeferredCall {
            id: id.into(),
            instruction: instruction.into(),
        }
    }

    #[test]
    fn complex_desktop_commands_do_not_wait_for_cloud_dispatch() {
        for command in ["把这个搜索结果的内容整理到一份 PPT 里。", "在邮件里搜索项目周报", "切换到日历，查看今天的安排，然后切回浏览器", "打开访达，找到下载目录里最新的图片并用预览打开"] {
            assert!(route_desktop_transcript(command), "{command}");
        }
        for chat in ["如果打开日历会怎么样", "不要打开浏览器", "你好吗？", "教我切换到日历", "打开微信有什么用？"] {
            assert!(!route_desktop_transcript(chat), "{chat}");
        }
    }

    #[test]
    fn browser_commands_have_a_local_plan_from_the_final_transcript() {
        assert_eq!(
            local_voice_plan("你好，打开电脑浏览器。")
                .unwrap()
                .single_open(),
            Some(crate::navigation::DEFAULT_BROWSER)
        );
        for (transcript, browser, query) in [
            (
                "打开电脑浏览器，搜索一下技术 up 主小富哥。",
                crate::navigation::DEFAULT_BROWSER,
                "技术 up 主小富哥",
            ),
            (
                "打开谷歌浏览器搜索技术 up 主，小富哥。",
                "Google Chrome",
                "技术 up 主，小富哥",
            ),
            (
                "打开 Chrome 搜索技术 up 主，小富哥。",
                "Google Chrome",
                "技术 up 主，小富哥",
            ),
        ] {
            assert!(local_voice_plan(transcript).is_none());
            assert_eq!(crate::research::search_answer(transcript),
                Some(crate::research::BrowserAnswer::Search { browser, query:query.into() }));
        }
        assert!(local_voice_plan("怎么越来越差？").is_none());
        assert!(
            local_voice_plan("打开电脑浏览器，搜索一下今天的天气是多少温度，告诉我。").is_none()
        );
        assert!(local_voice_plan("打开浏览器搜索天气，把结果保存到桌面").is_none());
    }

    #[test]
    fn paraphrased_tool_call_can_only_receive_a_locally_dispatched_result() {
        let transcript = "你好，打开电脑浏览器。";
        let task = crate::coordinator::TaskId::next();
        let mut turn = VoiceTurn::Transcribed {
            text: transcript.into(),
            local_result: Some(LocalVoiceResult::Running(task)),
        };
        assert_eq!(
            turn.defer_or_match(call("open", "打开默认浏览器")),
            Some(Ok((
                transcript.into(),
                Some(LocalVoiceResult::Running(task))
            ))),
        );
        assert!(matches!(
            turn.defer_or_match(call("retry", transcript)),
            Some(Err(_))
        ));
    }

    #[test]
    fn old_tool_arguments_cannot_replace_current_speech() {
        let mut turn = VoiceTurn::Listening(None);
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
        let mut turn = VoiceTurn::Listening(None);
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
        assert_eq!(
            turn.defer_or_match(pending),
            Some(Ok((transcript.into(), None)))
        );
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
            crate::intent::classify("别做了。"),
            crate::intent::Act::Stop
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
