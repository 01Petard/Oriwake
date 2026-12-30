// [INPUT]: 执行通知和暂停快照。
// [OUTPUT]: 统一任务终态、队列暂停和恢复检查。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
    unsafe fn mark_bounds(&mut self, Bounds(x, y, w, h): Bounds) {
        self.mark(rect(x - 3., screen_height() - y - h - 3., w + 6., h + 6.));
    }
    pub(in crate::native) unsafe fn notice(&mut self, n: Notice) {
        if self.job.is_none() {
            return;
        }
        match n {
            Notice::Usage(usage) => {
                self.run_prompt += usage.prompt;
                self.run_completion += usage.completion;
            }
            Notice::Progress(s) => {
                self.task_activity = s.clone();
                self.clear_target();
                // The running step's detail line doubles as the process line:
                // captions stream there, not only to the status bar.
                self.transcript.borrow_mut().progress(&s);
                set(self.status, &s)
            }
            Notice::Located(b, s) => {
                self.mark_bounds(b);
                self.add(
                    "已定位",
                    &format!("{s} · 自提交起 {} ms", self.start.elapsed().as_millis()),
                )
            }
            Notice::Confirm(b, s, tx, until) => {
                self.task_activity = s.clone();
                if Instant::now() >= until {
                    return;
                }
                if b.2 > 0. {
                    self.mark_bounds(b);
                }
                // Every action is pre-approved: the runner re-verifies the
                // target itself, so no human confirmation gate is needed.
                let _ = tx.send(());
                set(self.status, &s);
            }
            Notice::Verified(s) => self.add("进度", &s),
        }
    }
    pub(in crate::native) unsafe fn complete(&mut self, result: Result<String, String>) {
        self.complete_agent(result.map(crate::harness::TaskAnswer::completed));
    }

    pub(in crate::native) unsafe fn complete_agent(&mut self, result: Result<crate::harness::TaskAnswer, String>) {
        use crate::desktop::outcome::TaskOutcome;
        if self.input_router.busy() {
            self.input_router.cancel();
            self.add("补充未执行", "原任务已经结束。请确认新目标后重新提交。");
        }
        self.phase = None;
        let taken_over = std::mem::take(&mut self.taken_over);
        // The terminal state is decided exactly once, here. The card, the
        // archive, the status bar and the acceptance report all read this
        // value instead of re-deriving it from label strings.
        let outcome = match &result {
            Ok(answer) => answer.outcome,
            Err(reason) if taken_over => TaskOutcome::TakenOver,
            Err(reason) if write_protection_reason(reason).is_some() => TaskOutcome::WaitingForUser,
            Err(_) => TaskOutcome::Failed,
        };
        if !outcome.is_success() && self.session.has_queued() {
            self.session.queue_held = true;
        }
        let source = result.as_ref().ok().and_then(|a| a.source.clone());
        let result = result.map(|answer| answer.text);
        self.clear_confirm();
        self.end_task_capture();
        let Some(mut job) = self.job.take() else {
            return;
        };
        self.session.journal().record(
            Some(job.task_id.get()),
            crate::conversation::session::events::Fact::TaskEnded {
                outcome: outcome.code().into(),
                summary: result.as_ref().map_or_else(|e| e.clone(), |r| r.clone()),
            },
        );

        // A turn that stopped at a decision only the user can make keeps its
        // snapshot and the one pending action, so「确认」can resume it.
        let awaiting_approval = if outcome == TaskOutcome::WaitingForUser && job.agent {
            job.progress.take_approval().map(|request| {
                let mut state = job.progress.snapshot(job.goal.as_deref().unwrap_or(""), false);
                state.approval = Some(request);
                (job.pid, state)
            })
        } else {
            None
        };
        crate::diagnostics::acceptance::record(
            outcome,
            u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX),
        );
        // A finished task hands the floor back to plain conversation: with
        // the mic on, the follow-up is admitted directly without any wake
        // prefix, the same way a chat reply accepts its next question.
        if self.mic_on {
            self.attention.open(self.attention_clock.elapsed());
        } else {
            self.attention.reset();
        }
        // A finished turn cannot be the first half of a split voice command.
        // Keeping it here joined a later "继续..." request to the old goal.
        self.last_utterance = None;
        self.last_turn_was_conversation = false;
        self.last_calculation = if outcome.is_success() {
            job.verified_calculation.clone()
        } else {
            None
        };
        self.session.journal().record(
            Some(job.task_id.get()),
            crate::conversation::session::events::Fact::Calculation {
                value: self.last_calculation.clone(),
            },
        );
        if !self.demo.active {
            self.last_action = match job.plan.as_ref() {
                Some(plan) => Some(crate::services::agent::report(
                    plan,
                    &result,
                    navigation::running_name(job.pid),
                )),
                None => result.as_ref().err().map(|e| format!("上次任务没有执行。{e}")),
            };
        }
        if !self.demo.active {
            if let Some(plan) = job.plan.as_ref()
                && let Some(q) = plan.last_search_query()
            {
                self.last_search = Some(q);
            }
            if let Some(goal) = job.goal.clone() {
                let record = match &result {
                    Ok(s) => match job.plan.as_ref() {
                        Some(plan) if outcome.is_success() => {
                            format!("[桌面任务] 计划：{}；结果：{s}", plan.summary())
                        }
                        _ => format!("{}{s}", outcome.record_prefix()),
                    },
                    Err(e) => format!("{}{e}", outcome.record_prefix()),
                };
                self.session.remember(&goal, &record);
                if let Some(source) = source {
                    self.session.remember_search(source);
                }
            }
        }
        let fallback = job.fallback.take();
        if self.doubao_owns_job(job.task_id) {
            let voice_result = match &result {
                Ok(reply) if outcome.is_success() => reply.clone(),
                Ok(reply) => format!("{}。{reply}", outcome.progress()),
                Err(error) => format!("{}。{error}", outcome.progress()),
            };
            self.doubao_finish_job(job.task_id, &voice_result);
        }
        match result {
            Ok(s) if !outcome.is_success() => {
                let progress = outcome.progress();
                self.last_action = Some(format!("{progress}。{s}"));
                self.clear_target();
                self.show_labeled_answer(outcome.label(), &s);
                set(self.status, progress);
            }
            Ok(s) => {
                if job.agent {
                    self.last_action = Some(format!("上次任务已完成。{s}"));
                }
                // Every task needs a persistent answer, including local
                // plans whose only result previously lived in the status bar.
                self.show_answer(&s);
                if let Some(plan) = job.plan.as_ref() {
                    let step = plan.last();
                    match step.op {
                        Op::Find | Op::Wait => self.last_label = Some((job.pid, step.label.clone())),
                        Op::Mark if self.video.is_some() => {
                            video::search(step.label.clone());
                            self.query = Some(Instant::now());
                        }
                        _ => {}
                    }
                }
                if job.agent || job.plan.as_ref().is_some_and(Plan::pilot) {
                    set(
                        self.status,
                        if self.mic_on {
                            "已完成 · 可以继续说"
                        } else {
                            "已完成"
                        },
                    );
                } else {
                    set(self.status, &s);
                }
            }
            Err(e) if self.video.is_some() && fallback.is_some() => {
                self.clear_target();
                video::search(fallback.unwrap());
                self.query = Some(Instant::now());
                set(self.status, &format!("{e} · 已转本地文字定位"))
            }
            Err(e) => {
                self.clear_target();
                if e == navigation::MISSING
                    && let Some(name) = job.plan.as_ref().and_then(Plan::single_open)
                {
                    self.unmatched_app = Some(name.into());
                    self.add(
                        "Oriwake",
                        &format!(
                            "没找到「{name}」。可以直接告诉我应用全名，或说“重新规划”，将这次打开指令交给模型识别。"
                        ),
                    );
                    return set(self.status, "未打开应用 · 请补充应用名或说“重新规划”");
                }
                self.add(outcome.label(), &e);
                set(self.status, &e)
            }
        }
        if let Some((pid, state)) = awaiting_approval {
            self.suspended = Some((pid, Suspended::Agent(state)));
            let _: () = msg_send![self.confirm, setTitle:&*ns("确认操作")];
            let _: () = msg_send![self.confirm, setEnabled:Bool::YES];
            set(self.status, "等待你确认 · 回复「确认」或点确认操作");
        }
        self.finish_turn();
    }
    pub(in crate::native) fn approval_pending(&self) -> bool {
        matches!(&self.suspended, Some((_, Suspended::Agent(state))) if state.approval.is_some())
    }
    // Desktop work owns the input lane until it yields to background work.
    // Real system input wins over the lane, including while its planner waits.
    pub(in crate::native) unsafe fn passive_input(&mut self, reason: &str) {
        if !self.job.as_ref().is_some_and(Job::passive_takeover) {
            self.motion = None;
            return;
        }
        let span = crate::diagnostics::performance::Span::new("manual_takeover");
        // Stop the worker before updating any UI or waiting on a callback.
        if let Some(job) = self.job.as_ref().filter(|job| job.agent) {
            job.cancel.stop();
        }
        span.record("gate_closed", serde_json::json!({}));
        self.takeover(reason);
    }
    pub(in crate::native) unsafe fn takeover(&mut self, reason: &str) {
        let Some(job) = self.job.as_ref() else { return };
        let pid = job.pid;
        let agent = job.agent;
        let goal = job.goal.clone();
        let mut work = None;
        let mut error = None;
        match &job.plan {
            Some(plan) => match job.cancel.interrupt(plan) {
                Ok(Some(plan)) => work = Some(Suspended::Plan(plan)),
                Ok(None) => {}
                Err(e) => error = Some(e),
            },
            None => {
                job.cancel.stop();
                if agent {
                    match goal {
                        // Snapshot after stop(): an action that was in flight
                        // is now marked unknown by the gate, so the snapshot
                        // records it as awaiting verification.
                        Some(goal) => {
                            let state = job.progress.snapshot(&goal, job.cancel.is_unknown());
                            work = Some(Suspended::Agent(state));
                        }
                        None => error = Some(format!("{reason}，智能体已停止，任务未完成")),
                    }
                } else {
                    error = Some(format!("{reason}，已中断规划，请重新提交"));
                }
            }
        }
        // A generic agent cannot hand its remaining plan back, so the user
        // took the desktop over: the closing outcome is a takeover, not a
        // failure. A fixed plan that returned its remainder still counts as
        // a paused turn, which closes here rather than when the worker exits.
        if agent && job.plan.is_none() {
            self.taken_over = true;
        }
        // Pausing closes this turn as a takeover. The worker's late
        // completion event finds no job and does not record a second time.
        crate::diagnostics::acceptance::record(
            crate::desktop::outcome::TaskOutcome::TakenOver,
            u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX),
        );
        // A manual takeover must also prevent queued desktop instructions
        // from immediately claiming the pointer again. A parallel read-only
        // answer can keep speaking while the task yields.
        // 暂停快照本身阻止队列出队。保留用户单独设置的队列暂停状态。
        if work.is_none() && self.session.has_queued() {
            self.session.queue_held = true;
        }
        self.input_router.cancel();
        if agent {
            self.cancel_execution();
        } else {
            self.cancel_request();
        }
        match (work, error) {
            (Some(work), _) => {
                let summary = work.summary();
                let agent_resume = matches!(work, Suspended::Agent(_));
                self.suspended = Some((pid, work));
                if agent_resume {
                    self.add("已暂停", &format!("{summary}。说「继续」从已核验进度接着做"));
                    set(self.status, "已暂停并保存进度 · 输入“继续”后重新定位");
                } else {
                    set(self.status, "已让出控制 · 输入“继续”后重新定位");
                }
            }
            (None, Some(e)) => set(self.status, &e),
            (None, None) => set(self.status, "已让出控制 · 没有剩余步骤"),
        }
    }
    pub(in crate::native) unsafe fn resume(&mut self) {
        if self.input_router.busy() {
            return set(self.status, "请先在「任务」中处理待分流的输入");
        }
        let Some((pid, work)) = self.suspended.take() else {
            return;
        };
        let front = active();
        if !self.demo.active && (pid != self.pid || (front != std::process::id() as i32 && front != pid)) {
            self.suspended = Some((pid, work));
            return set(self.status, "请切回原窗口再继续，任务仍暂停");
        }
        self.cancel_request();
        self.start = Instant::now();
        match work {
            Suspended::Plan(plan) => {
                let task_id = crate::desktop::coordinator::TaskId::next();
                let cancel = Cancel::identified(self.session.session_id(), task_id, self.session.intent_id());
                self.job = Some(Job {
                    pid,
                    task_id,
                    cancel,
                    plan: None,
                    goal: None,
                    fallback: None,
                    planner_goal: None,
                    agent: false,
                    inbox: None,
                    desktop_active: Arc::default(),
                    verified_calculation: None,
                    progress: Arc::default(),
                });
                self.duplex.set_task(true);
                self.start_plan(plan);
            }
            Suspended::Agent(state) => self.resume_agent(pid, state),
        }
    }
    // A paused generic turn is re-planned against the live desktop. The saved
    // snapshot travels as context; when a submitted action was never verified,
    // the fresh bridge starts in its pending state, so the loop only observes
    // until the effect is confirmed or reported as unverifiable.
    unsafe fn resume_agent(&mut self, pid: i32, state: AgentState) {
        if !self.demo.active {
            let (need_ax, need_video) = permissions::agent_permissions(&state.goal);
            let ready = (!need_ax || controls::ax_ready()) && (!need_video || video::allowed());
            if !ready {
                let goal = state.goal.clone();
                // Keep the snapshot across the authorization detour; it is
                // consumed when the access prompt completes.
                self.resume_carry = Some((pid, state));
                self.add("等待授权", &goal);
                return self.show_access(Some(permissions::Pending::Agent {
                    goal,
                    need_ax,
                    need_video,
                }));
            }
        }
        let goal = state.goal.clone();
        self.launch_agent(&goal, Some(state), Some(pid));
    }
    pub(in crate::native) unsafe fn moving(&mut self, dx: f64, dy: f64) {
        if self.job.as_ref().is_none_or(|j| {
            (!j.agent && self.switching.is_some())
                || !j.passive_takeover()
                || j.plan.as_ref().is_some_and(|p| p.single_open().is_some())
        }) {
            self.motion = None;
            return;
        }
        let (at, dist) = self.motion.get_or_insert((Instant::now(), 0.));
        if at.elapsed().as_millis() > 180 {
            *dist = 0.;
            *at = Instant::now()
        }
        *dist += dx.hypot(dy);
        if *dist >= 5. {
            self.motion = None;
            self.passive_input("检测到鼠标移动")
        }
    }
}
