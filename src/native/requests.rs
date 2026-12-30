// [INPUT]: 输入来源、会话和任务状态。
// [OUTPUT]: 分派本机启动、专用任务、模型任务与追加输入。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
    // 控制指令先执行。补充交给分流器，只有明确的后续任务进入队列。
    pub(super) unsafe fn route_input(&mut self, shown: String, from_queue: bool) {
        self.route_input_from(shown, from_queue, if from_queue { "queue" } else { "text" });
    }
    pub(super) unsafe fn route_input_from(&mut self, shown: String, from_queue: bool, source: &str) {
        let trimmed = shown.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let timing = if source == "local_asr" || source == "doubao" {
            self.voice_timing.take()
        } else {
            None
        }
        .unwrap_or_else(|| crate::diagnostics::performance::Span::new("input"));
        timing.record("final",serde_json::json!({"source":source,"task_id":self.job.as_ref().map(|j| j.task_id.get()),"revision":self.job.as_ref().map(|j| j.cancel.revision())}));
        if source != "doubao" {
            self.session.journal().record(
                self.job.as_ref().map(|job| job.task_id.get()),
                crate::conversation::session::events::Fact::Input {
                    source: source.into(),
                    text: trimmed.clone(),
                },
            );
        }
        // New input is a barge-in: any new content typed or spoken during
        // reading stops the current speech at once before it is handled.
        // Speed and annotation controls are not conversation and keep reading.
        let guidance_command = crate::conversation::guidance::parse(&trimmed);
        let control_only = matches!(
            guidance_command.as_ref(),
            Some(
                crate::conversation::guidance::Command::ClearAnnotation
                    | crate::conversation::guidance::Command::ActionSpeed(_)
                    | crate::conversation::guidance::Command::ModelSpeed(_)
                    | crate::conversation::guidance::Command::Annotations(_)
            )
        );
        if !control_only && (self.resume_voice.is_some() || self.playback.has_pending()) {
            self.interrupt_playback();
            set(self.status, "已打断朗读");
        }
        let dataflow_command = crate::diagnostics::dataflow::parse_command(&trimmed);
        let confirming_history = self.history_delete_pending
            && matches!(
                dataflow_command,
                Some(crate::diagnostics::dataflow::Command::ConfirmDeleteHistory)
            );
        if self.history_delete_pending && !confirming_history {
            self.history_delete_pending = false;
        }
        if let Some(command) = guidance_command {
            let handle = match command {
                crate::conversation::guidance::Command::Continue => self.suspended.is_some(),
                _ => true,
            };
            if handle {
                self.guidance.task_active = self.job.is_some();
                self.guidance.queue = self.session.queued() as u32;
                self.guidance.suspended = self.suspended.is_some();
                let effect = self.guidance.route(&trimmed);
                if !matches!(effect, crate::conversation::guidance::Effect::Ignored) {
                    self.route_guidance(effect, &trimmed, from_queue);
                    return;
                }
            }
        }
        if let Some(command) = dataflow_command {
            if !from_queue {
                self.add("你", &trimmed);
            }
            self.route_dataflow(command);
            return;
        }
        if crate::conversation::attention::silence(
            crate::conversation::attention::invocation(&trimmed).unwrap_or(&trimmed),
        ) {
            if !from_queue {
                self.add("你", &trimmed);
            }
            self.cancel_conversation();
            self.interrupt_playback();
            set(self.status, "已停止朗读 · 任务状态保持");
            return;
        }
        // A pending confirmation is answered only by the user's own reply.
        // Window, page and file text never reach this path.
        if self.job.is_none() && self.approval_pending() && crate::desktop::approval::is_confirmation(&trimmed) {
            if !from_queue {
                self.add("你", &trimmed);
            }
            self.resume();
            return;
        }
        use crate::conversation::intent::{self, Act};
        let act = intent::classify(&trimmed);
        if self.job.is_some() && matches!(&act, Act::Correction(rest) if rest.is_empty()) {
            set(self.status, "当前任务继续 · 请说完整的更正内容");
            return;
        }
        if self.guided.is_some() && matches!(act, Act::Pause | Act::Resume) {
            self.pause_guided(matches!(act, Act::Pause));
            return;
        }
        let task_active = self.job.is_some();
        let busy = task_active || self.suspended.is_some();
        let replying = (self.session.busy || self.conversation.session.busy) && !busy;
        if !busy && !replying {
            self.start = Instant::now();
        }
        if !self.demo.active && !matches!(act, Act::Stop | Act::Pause | Act::Resume | Act::Filler) {
            if !from_queue {
                self.add("你", &trimmed);
            }
            if busy || self.input_router.busy() {
                self.route_during_task(trimmed, timing);
            } else {
                self.route_new_request(&trimmed);
                timing.record("start",serde_json::json!({"task_id":self.job.as_ref().map(|j| j.task_id.get()), "guided":self.guided.is_some()}));
            }
            return;
        }
        match act {
            Act::Filler => {
                set(
                    self.status,
                    if busy || replying {
                        "已忽略 · 杂音，任务继续"
                    } else {
                        "已忽略 · 杂音"
                    },
                );
            }
            Act::Ack if busy || replying => {
                set(self.status, "已忽略 · 附和声，任务继续");
            }
            Act::Ack => {
                self.last_input = Instant::now();
                if !from_queue {
                    self.add("你", &trimmed);
                }
                self.local_answer(if intent::is_greeting(&trimmed) {
                    "你好，我是 Oriwake。可以直接让我打开应用、操作窗口，或者提问。"
                } else {
                    "好的。"
                });
            }
            Act::Stop => self.stop_task(),
            Act::Pause => {
                if busy {
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    self.takeover("收到暂停指令");
                    if self.suspended.is_some() {
                        set(self.status, "已暂停 · 输入“继续”后重新定位");
                    }
                } else if replying {
                    self.cancel_request();
                    set(self.status, "已停止回答 · 可以继续提问");
                } else {
                    set(self.status, "当前没有正在进行的任务");
                }
            }
            Act::Resume => {
                if self.suspended.is_some() {
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    self.resume();
                    return;
                }
                if !busy && !replying && self.session.has_queued() {
                    self.session.queue_held = false;
                    return;
                }
                if busy || replying {
                    set(self.status, "正在处理，请稍候或说“停止”");
                    return;
                }
                if !from_queue {
                    self.add("你", &trimmed);
                }
                if !self.demo.active {
                    return self.route_new_request(&trimmed);
                }
                if self.last_turn_was_conversation {
                    return self.start_conversation(
                        "用户说“继续”。沿用上文接着回答尚未讲完的内容；若上一条回答已完整，简短询问想继续哪方面。不要重复或编造之前的对话。",
                    );
                }
                self.local_answer("当前没有需要继续的任务。");
            }
            Act::Correction(rest) => {
                if self.job.as_ref().is_some_and(|job| job.supplement(&trimmed)) {
                    self.session.clear_queue();
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    set(self.status, "已收到更正 · 正在取消旧计划并重新规划");
                    return;
                }
                if busy || replying {
                    let old = self
                        .job
                        .as_ref()
                        .and_then(|j| j.goal.clone())
                        .or_else(|| self.suspended.as_ref().map(|(_, p)| p.summary()));
                    if let Some(old) = old {
                        self.session.note_correction(&old, &trimmed);
                    }
                    self.session.clear_queue();
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    self.cancel_request();
                    self.suspended = None;
                    if rest.trim().is_empty() {
                        set(self.status, "已停止 · 请告诉我应该怎么改");
                        return;
                    }
                    self.add("改口", &format!("按新要求执行：{}", rest.trim()));
                    set(self.status, "已改口 · 正在按新要求执行");
                    return self.route_new_request(&rest);
                }
                if rest.trim().is_empty() {
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    return self.route_new_request(&trimmed);
                }
                if !from_queue {
                    self.add("你", &trimmed);
                }
                self.route_new_request(&rest);
            }
            Act::Next(text) => {
                if task_active {
                    let cleaned = intent::strip_connector(&text);
                    self.session.enqueue(trimmed.clone(), cleaned.clone());
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    self.add(
                        "队列",
                        &format!(
                            "已排入第 {} 项 · 当前任务完成后按顺序执行：{}",
                            self.session.queued(),
                            cleaned
                        ),
                    );
                    set(
                        self.status,
                        &format!("已加入队列 · 还有 {} 项待执行", self.session.queued()),
                    );
                    return;
                }
                if !from_queue {
                    self.add("你", &trimmed);
                }
                let cleaned = intent::strip_connector(&text);
                self.route_new_request(&cleaned);
            }
            Act::Chat(_) if busy && crate::conversation::intent::progress_question(&trimmed) => {
                if !from_queue {
                    self.add("你", &trimmed);
                }
                let progress = self.task_progress();
                self.conversation_answer(&progress, crate::services::model::Usage::default(), 0.);
            }
            Act::Chat(_)
                if crate::conversation::intent::concurrent_question(&trimmed)
                    && (busy || self.conversation.session.busy) =>
            {
                if !from_queue {
                    self.add("你", &trimmed);
                }
                self.start_conversation(&trimmed);
            }
            ref act
                if (matches!(act, Act::Chat(_))
                    || matches!(act, Act::Task(core) if intent::task_delivery_follow_up(core)))
                    && self.job.as_ref().is_some_and(|job| job.supplement(&trimmed)) =>
            {
                if !from_queue {
                    self.add("你", &trimmed);
                }
                set(self.status, "已收到补充 · 按更新后的目标继续");
            }
            Act::Task(_) | Act::Chat(_) => {
                if task_active {
                    self.session.enqueue(trimmed.clone(), trimmed.clone());
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    self.add(
                        "队列",
                        &format!("已排入第 {} 项 · 当前任务完成后按顺序执行", self.session.queued()),
                    );
                    set(
                        self.status,
                        &format!("已加入队列 · 还有 {} 项待执行", self.session.queued()),
                    );
                    return;
                }
                if !from_queue {
                    self.add("你", &trimmed);
                }
                self.route_new_request(&trimmed);
            }
        }
    }
    pub(super) unsafe fn run_channel_tick(&mut self) {
        if self.run_channel.is_none() {
            let Ok(spec) = std::fs::read_to_string(RUN_TRIGGER) else {
                return;
            };
            let mut tasks = Vec::new();
            let mut report = std::path::PathBuf::from("/tmp/wali-run-report.txt");
            for line in spec.lines() {
                if let Some(t) = line.strip_prefix("TASK ") {
                    tasks.push(t.to_string());
                } else if let Some(p) = line.strip_prefix("REPORT ") {
                    report = p.into();
                } else if let Some(d) = line.strip_prefix("AXDUMP ") {
                    // AXDUMP <pid> <limit> <needle> <out> — tree diagnostics
                    // from the trusted instance, where shell runs lack AX.
                    let t: Vec<&str> = d.splitn(4, ' ').collect();
                    let pid: i32 = t.first().and_then(|s| s.parse().ok()).unwrap_or(0);
                    let limit: usize = t.get(1).and_then(|s| s.parse().ok()).unwrap_or(4000);
                    if pid > 0 {
                        controls::dump_tree(pid, limit, t.get(2).copied().unwrap_or(""), t.get(3).copied());
                    }
                } else if let Some(p) = line.strip_prefix("PID ") {
                    // Seed the addressed app directly: AX operations do not
                    // need the frontmost verification that 切换到 performs,
                    // which cannot pass while the screen is locked.
                    if let Ok(pid) = p.trim().parse::<i32>()
                        && pid > 0
                    {
                        self.pid = pid;
                    }
                } else if line.trim() == "END" {
                    break;
                }
            }
            if tasks.is_empty() {
                let _ = std::fs::remove_file(RUN_TRIGGER);
                return;
            }
            let _ = std::fs::remove_file(RUN_TRIGGER);
            // A run-channel batch is a fresh end-to-end verification. Reset
            // all in-memory dialogue and reply state so a report cannot inherit
            // an old calculator answer, search result, transcript or queued
            // session from the GUI history. Do not touch the user's archive.
            self.session.reset();
            self.conversation.session.reset();
            self.last_reply = None;
            self.last_action = None;
            self.last_calculation = None;
            self.last_turn_was_conversation = false;
            self.last_search = None;
            self.last_utterance = None;
            self.last_label = None;
            self.clear_log();
            let _ = std::fs::write(&report, format!("== 开始 {} 项任务\n", tasks.len()));
            self.run_channel = Some(RunChannel {
                tasks,
                report,
                waiting: None,
                begin: Instant::now(),
            });
            return;
        }
        if self.job.is_some() || self.switching.is_some() || self.conversation.session.busy || self.session.busy {
            return;
        }
        let Some(mut ch) = self.run_channel.take() else {
            return;
        };
        if let Some(started) = ch.waiting.take() {
            append_report(
                &ch.report,
                &format!("   用时{}ms 「{}」\n", started.elapsed().as_millis(), text(self.status)),
            );
            if let Some((_, label)) = &self.last_label {
                append_report(&ch.report, &format!("   定位: {label}\n"));
            }
            self.last_label = None;
            if let Some(reply) = self.last_reply.take()
                && reply.trim() != text(self.status)
            {
                append_report(&ch.report, &format!("   回复: {}\n", reply.trim()));
            }
        }
        if let Some(task) = ch.tasks.first().cloned() {
            append_report(&ch.report, &format!("== 任务 {task}\n"));
            ch.tasks.remove(0);
            self.submit(task);
            ch.waiting = Some(Instant::now());
            self.run_channel = Some(ch);
        } else {
            let log: *const NSString = msg_send![self.log, string];
            append_report(
                &ch.report,
                &format!(
                    "== 应用日志\n{}\n== 完成 总耗时{}ms\n",
                    (*log).to_string(),
                    ch.begin.elapsed().as_millis()
                ),
            );
        }
    }
    pub(super) unsafe fn submit(&mut self, s: String) {
        self.route_input(s, false);
    }
    // 文本和语音共用执行入口。单步启动走本机，复合目标保留完整指令。
    pub(super) unsafe fn route_new_request(&mut self, goal: &str) {
        if self.demo.active {
            return self.dispatch(goal, false);
        }
        if goal.trim_end_matches(['。', '！']) == "重新规划" {
            if let Some(name) = self.unmatched_app.take() {
                return self.retry_open(name);
            }
            return self.local_answer("没有待重新规划的应用启动请求。");
        }
        self.cancel_execution();
        self.last_utterance = None;
        self.last_input = Instant::now();
        self.start = self.last_input;
        if let Some(plan) = crate::task::Plan::direct_launch(goal)
            && plan
                .single_open()
                .is_none_or(|name| navigation::installed(name).is_ok())
        {
            self.begin_job();
            if let Some(job) = self.job.as_mut() {
                job.goal = Some(goal.into());
                self.session.journal().record(
                    Some(job.task_id.get()),
                    crate::conversation::session::events::Fact::TaskStarted { goal: goal.into() },
                );
            }
            if let Err(reason) = self.persist_session_context_result() {
                return self.complete(Err(reason));
            }
            return self.start_plan(plan);
        }
        if !self.start_guided(goal) {
            self.start_agent(goal);
        }
    }
    // Run the next queued follow-up once nothing is running, replying or paused.
    pub(super) unsafe fn advance_queue(&mut self) {
        if self.session.queue_held
            || self.job.is_some()
            || self.suspended.is_some()
            || self.session.busy
            || self.streaming
            || self.conversation.session.busy
            || self.island.state == Surface::Config
        {
            return;
        }
        if self.input_router.busy() {
            return;
        }
        let Some((_, text)) = self.session.next_queued() else {
            return;
        };
        if crate::conversation::intent::is_ignorable(&text) {
            return;
        }
        self.add("队列", &format!("接着执行：{text}"));
        set(self.status, "正在执行队列中的下一项…");
        self.route_input(text, true);
    }
    pub(super) unsafe fn dispatch(&mut self, s: &str, announce: bool) {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return;
        }
        self.cancel_execution();
        // Keep execution in the compact voice surface. Details are available
        // only when the user expands the panel; submitting text must not
        // implicitly open the transcript.
        // A spoken sentence may arrive in two pieces. Join the second piece to
        // the previous turn when the result is still one clear desktop request.
        let combined = self.last_utterance.as_ref().and_then(|(prev, at)| {
            (at.elapsed().as_secs() < 40 && crate::desktop::navigation::continues(prev, trimmed))
                .then(|| format!("{prev}{trimmed}"))
        });
        let usable = combined.filter(|text| {
            !matches!(
                crate::desktop::navigation::route(text),
                crate::desktop::navigation::Route::Other
            ) || crate::services::research::digest_intent(text).is_some()
                || crate::services::agent::wants_action(text)
        });
        self.last_utterance = Some((usable.clone().unwrap_or_else(|| trimmed.to_owned()), Instant::now()));
        self.last_input = Instant::now();
        self.start = self.last_input;
        if announce {
            self.add("你", trimmed);
        }
        let spoken = usable.as_deref().unwrap_or(trimmed);
        let (goal, plan) = if let Some(g) = ["任务：", "任务:", "任务 "].iter().find_map(|k| spoken.strip_prefix(k))
        {
            (g.trim_start_matches([' ', ':', '：']), true)
        } else {
            (spoken, false)
        };
        if goal.is_empty() {
            return set(self.status, "请先输入桌面任务");
        }
        if matches!(
            goal.trim_end_matches('。'),
            "点击它" | "点它" | "帮我点一下" | "点击这个"
        ) {
            if let Some((pid, label)) = self.last_label.clone()
                && pid == self.pid
            {
                return self.literal(crate::task::Op::Press, label);
            }
            return set(self.status, "请先定位按钮，或输入明确的按钮名");
        }
        if !self.demo.active && goal.trim_end_matches(['。', '！']) == "重新规划" {
            if let Some(name) = self.unmatched_app.take() {
                return self.retry_open(name);
            }
            return self.local_answer("没有待重新规划的应用启动请求。");
        }
        if !self.demo.active
            && matches!(
                goal.trim_end_matches('。'),
                "电脑权限" | "权限设置" | "打开电脑权限" | "开启电脑控制"
            )
        {
            return self.show_access(None);
        }
        if !self.demo.active {
            if let Some(count) = tracking::requested(goal) {
                return tracking::start(self, goal, count);
            }
            match goal.trim_end_matches(['。', '！']) {
                "开启屏幕感知" | "打开屏幕感知" => {
                    if self.capture.is_requested() {
                        return set(self.status, "屏幕感知已开启或正在启动");
                    }
                    return self.handle(5);
                }
                "关闭屏幕感知" | "停止屏幕感知" => {
                    if !self.capture.is_requested() {
                        return set(self.status, "屏幕感知已关闭");
                    }
                    return self.handle(5);
                }
                _ => {}
            }
            for prefix in ["看屏操作", "看屏协作", "看图操作", "看屏执行", "帮我看屏"] {
                if let Some(task) = goal.strip_prefix(prefix) {
                    return self.offer_assist(
                        task.trim_start_matches([' ', ':', '：', '，', ',']),
                        prefix == "看图操作",
                    );
                }
            }
        }
        if let Some(plan) = self.previous_search_export_plan(goal) {
            return self.start_user_plan(goal, plan);
        }
        if !self.demo.active
            && (crate::services::calculator::requested(goal).is_some()
                || self
                    .last_calculation
                    .as_ref()
                    .is_some_and(|value| crate::services::calculator::continuation(goal, value).is_some()))
        {
            return self.start_agent(goal);
        }
        if !self.demo.active
            && let Some(key) = controls::pilot::shortcut(goal)
        {
            return self.literal(crate::task::Op::Shortcut, key);
        }
        if !self.demo.active
            && (crate::services::research::conversion_tool(goal).is_some()
                || crate::documents::presentation::requested(goal)
                || crate::services::research::needs_planning(goal))
        {
            return self.start_agent(goal);
        }
        if !self.demo.active && crate::documents::document::requested(goal) {
            return self.new_document(goal);
        }
        if self.local_route(goal) {
            return;
        }
        if self.demo.active && !matches!(classify(goal), Local::Stop) {
            return self.desktop(goal, false);
        }
        match classify(goal) {
            Local::Stop => self.stop(),
            Local::Find(_) | Local::Press(_) => {
                self.last_label = None;
                self.desktop(goal, plan);
            }
            _ if plan
                || ["等待", "勾选", "取消勾选", "向下滚动", "向上滚动", "滚动"]
                    .iter()
                    .any(|k| goal.starts_with(k)) =>
            {
                self.desktop(goal, plan)
            }
            // Everything else is free-form: hand the whole request to the
            // tool-calling agent loop and let the model choose tools or reply.
            _ => {
                if crate::services::agent::asks_result(goal) {
                    let answer = self
                        .last_action
                        .as_deref()
                        .unwrap_or("当前对话还没有可核实的桌面任务结果。")
                        .to_owned();
                    return self.local_answer(&answer);
                }
                if let Some(answer) = crate::services::agent::introduction(goal) {
                    return self.local_answer(answer);
                }
                self.start_agent(goal)
            }
        }
    }
}
