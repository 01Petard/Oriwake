// [INPUT]: 用户目标和任务计划。
// [OUTPUT]: 启动任务线程并在取消时撤销分流与专用任务。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
    pub(super) unsafe fn end_task_capture(&mut self) {
        self.stop_task_capture();
    }
    // Agent tool `screen_task` asks the main thread for the shared capture
    // stream before the on-screen planner can observe anything.
    pub(in crate::native) unsafe fn agent_capture(&mut self, token: Cancel, reply: navigation::Reply) {
        match self.video_request(video::CaptureOwner::Task) {
            video::CaptureRequest::Reuse => {
                let _ = reply.send(token.check().map(|_| std::process::id() as i32));
            }
            video::CaptureRequest::Wait => {
                if let Some((_, previous)) = self.agent_capture.replace((token, reply)) {
                    let _ = previous.send(Err("屏幕感知请求已更新".into()));
                }
            }
            video::CaptureRequest::Start => {
                if !video::allowed() {
                    let _ = reply.send(Err(video::screen_permission_error().into()));
                    return;
                }
                if let Some((_, previous)) = self.agent_capture.replace((token, reply)) {
                    let _ = previous.send(Err("屏幕感知请求已更新".into()));
                }
                set(self.status, "正在启动屏幕感知…");
                self.begin_capture(video::CaptureOwner::Task);
            }
        }
    }
    pub(in crate::native) unsafe fn cancel_request(&mut self) {
        if let Some(job) = self.job.as_ref() {
            job.cancel.stop();
        }
        self.input_router.cancel();
        self.cancel_conversation();
        self.conversation.session.reset();
        self.cancel_execution();
    }
    pub(in crate::native) unsafe fn cancel_execution(&mut self) {
        if self.job.is_some() || self.suspended.is_some() {
            self.attention.reset();
        }
        if let Some(job) = self.job.as_ref() {
            job.cancel.stop();
        }
        self.end_task_capture();
        self.close_access();
        self.suspended = None;
        self.switching = None;
        self.motion = None;
        if let Some(h) = self.http.take() {
            h.abort()
        }
        if let Some(job) = self.job.as_ref() {
            self.session.journal().record(
                Some(job.task_id.get()),
                crate::conversation::session::events::Fact::TaskEnded {
                    outcome: "interrupted".into(),
                    summary: "任务已中断，已提交但未知的动作必须重新核验。".into(),
                },
            );
            self.persist_session_context();
        }
        // An interrupted task is still part of the conversation record.
        if let Some(goal) = self.job.as_ref().and_then(|j| j.goal.clone())
            && !self.demo.active
        {
            self.session.remember(&goal, "[桌面任务] 已中断，尚未完成");
        }
        if self.job.is_some() || self.session.busy {
            self.remember_item(Item::Interrupted);
        }
        if let Some(task) = self.job.as_ref().map(|job| job.task_id)
            && self.doubao_owns_job(task)
        {
            self.doubao_finish_job(task, "桌面任务已中断。若有动作已经提交，请先核对结果。");
        }
        self.input_router.cancel();
        self.cancel_guided();
        self.phase = None;
        self.job = None;
        self.duplex.set_task(false);
        if !self.conversation.session.busy {
            self.interrupt_playback();
        }
        self.session.interrupt();
        if self.streaming {
            self.append("  · 已打断\n\n");
            self.streaming = false;
            self.transcript.borrow_mut().interrupt_stream("已打断");
        } else {
            self.transcript.borrow_mut().end_activity();
        }
        self.transcript.borrow_mut().stop_busy();
        self.clear_target();
    }
    pub(in crate::native) unsafe fn clear_confirm(&self) {
        let _: () = msg_send![self.confirm,setEnabled:Bool::NO];
        let _: () = msg_send![self.confirm,setTitle:&*ns("确认操作")];
    }
    pub(in crate::native) unsafe fn review_plan(&mut self, plan: Plan) {
        let Some(job) = self.job.as_mut() else { return };
        // Resolve before presenting a generated launch. One correction is
        // allowed here, never after a launch or a control action was attempted.
        if let Some(name) = plan.opening()
            && let Err(error) = navigation::installed(name)
        {
            if error == navigation::MISSING
                && let Some(goal) = job.planner_goal.take()
            {
                return self.request_plan(goal, Some(name.into()));
            }
            return self.complete(Err(format!("无法打开「{name}」。{error}")));
        }

        // Every validated plan runs immediately. Only the launcher check above
        // gates a job, and the runner itself still verifies each target before
        // it acts or types.
        self.start_plan(plan);
    }
    unsafe fn request_plan(&mut self, goal: String, missing: Option<String>) {
        let context = self.session.recent(6);
        let Some(job) = self.job.as_mut() else { return };
        job.planner_goal = missing.is_none().then(|| goal.clone());
        job.goal = Some(goal.clone());
        let id = self.session.revision;
        let p = self.profile.clone();
        let tx = self.tx.clone();
        set(
            self.status,
            if missing.is_some() {
                "应用未匹配 · 正在重新规划"
            } else {
                "正在规划 · 只发送本次指令"
            },
        );
        self.http = Some(crate::services::model::spawn(async move {
            let _ = tx.send(Event::Plan(id, p.plan(goal, missing, Some(context)).await));
        }));
    }
    pub(in crate::native) unsafe fn begin_job(&mut self) {
        self.clear_confirm();
        self.task_activity.clear();
        self.phase = None;
        self.last_action = None;
        self.unmatched_app = None;
        self.last_label = None;
        self.taken_over = false;
        self.resume_carry = None;
        {
            let model = self.profile.model.clone();
            self.transcript.borrow_mut().start_busy(&model);
        }
        let task_id = crate::desktop::coordinator::TaskId::next();
        let cancel = Cancel::identified(self.session.session_id(), task_id, self.session.intent_id());
        self.job = Some(Job {
            pid: self.pid,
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
            progress: Arc::new(AgentProgress::for_task(self.session.journal(), task_id.get())),
        });
        self.duplex.set_task(true);
    }
    pub(in crate::native) unsafe fn offer_assist(&mut self, goal: &str, image: bool) {
        self.begin_job();
        if let Some(job) = self.job.as_mut() {
            job.goal = Some(goal.into());
        }
        match Plan::assist(goal, image) {
            Ok(plan) => self.review_plan(plan),
            Err(e) => self.complete(Err(e)),
        }
    }
    pub(in crate::native) unsafe fn new_document(&mut self, goal: &str) {
        self.begin_job();
        if let Some(job) = self.job.as_mut() {
            job.goal = Some(goal.into());
        }
        if let Some(draft) = crate::documents::document::Draft::literal(goal) {
            return match Plan::document(draft) {
                Ok(plan) => self.start_plan(plan),
                Err(e) => self.complete(Err(e)),
            };
        }
        set(self.status, "正在起草文档…");
        let p = self.profile.clone();
        let tx = self.tx.clone();
        let id = self.session.revision;
        let goal = goal.to_owned();
        self.http = Some(crate::services::model::spawn(async move {
            let _ = tx.send(Event::Plan(id, p.draft(goal).await));
        }));
    }
    pub(in crate::native) unsafe fn retry_open(&mut self, name: String) {
        self.begin_job();
        self.request_plan(format!("打开{name}"), Some(name))
    }
    pub(in crate::native) unsafe fn desktop(&mut self, goal: &str, allow_model: bool) {
        // Compound research/digest requests need the LLM to decide the
        // sequence and the post-search action. The old local shortcut could
        // turn the whole sentence into one browser query and skip planning.
        if allow_model && !self.demo.active && crate::services::research::needs_planning(goal) {
            return self.start_agent(goal);
        }
        let local = Plan::local(goal);
        if allow_model && !self.demo.active {
            if local.is_err() {
                return self.start_agent(goal);
            }
            if let Ok(plan) = &local
                && let Some(name) = plan.single_open()
                && navigation::installed(name).is_err_and(|e| e == navigation::MISSING)
            {
                return self.start_agent(goal);
            }
        }
        self.begin_job();
        if let Some(job) = self.job.as_mut() {
            job.goal = Some(goal.into());
        }
        match local {
            // An application name the local matcher cannot resolve, or a
            // sentence the local grammar cannot express, goes to the agent
            // loop: the model plans, calls tools, and observes each result.
            Ok(plan) if allow_model && !self.demo.active => {
                if let Some(name) = plan.single_open()
                    && let Err(e) = navigation::installed(name)
                {
                    if e == navigation::MISSING {
                        return self.start_agent(goal);
                    }
                    return self.complete(Err(e.into()));
                }
                self.start_plan(plan)
            }
            Ok(plan) => self.start_plan(plan),
            Err(_) if allow_model => self.start_agent(goal),
            Err(e) => self.complete(Err(e)),
        }
    }
    // Run the tool-calling agent loop on a worker thread. Actions reach the
    // main thread through the same Resource/Switch requests the plan runner
    // uses, so every launch, file write and app open stays verified there.
    pub(in crate::native) fn previous_search_export_plan(&self, goal: &str) -> Option<Plan> {
        if self.demo.active {
            return None;
        }
        let recent = self.session.recent_turns(1);
        Plan::document(crate::services::research::previous_search_markdown(
            goal,
            recent.last()?,
        )?)
        .ok()
    }

    pub(in crate::native) unsafe fn start_user_plan(&mut self, goal: &str, plan: Plan) {
        self.begin_job();
        if let Some(job) = self.job.as_mut() {
            job.goal = Some(goal.to_owned());
        }
        self.start_plan(plan);
    }

    pub(in crate::native) unsafe fn start_agent(&mut self, goal: &str) {
        self.start_agent_authorized(goal);
    }
    pub(in crate::native) unsafe fn start_agent_authorized(&mut self, goal: &str) {
        self.launch_agent(goal, None, None);
    }
    // Run the tool-calling agent loop, optionally continuing a turn the user
    // paused. `resume` is the snapshot taken at that pause; `resume_pid` pins
    // the application the snapshot belongs to.
    pub(in crate::native) unsafe fn launch_agent(
        &mut self,
        goal: &str,
        resume: Option<AgentState>,
        resume_pid: Option<i32>,
    ) {
        self.begin_job();
        let mut context = self.session.recent(6);
        let event_context = self.session.journal().context();
        if !event_context.is_empty() {
            context.push_str(&format!("\n{event_context}"));
        }
        if let Some(value) = self.session.journal().calculation() {
            context.push_str(&format!("\n上一轮经计算器核验的显示值：{value}。若继续运算，调用 calculator_compute 时传 expected_previous，执行器会再次核对当前显示。"));
        }

        if let Some(query) = &self.last_search {
            context.push_str(&format!("\n上次搜索关键词：{query}"));
        }
        let artifacts = crate::documents::artifacts::context(3);
        if !artifacts.is_empty() {
            context.push('\n');
            context.push_str(&artifacts);
        }
        if let Some(name) = navigation::running_name(self.pid) {
            context.push_str(&format!(
                "\n本轮开始时目标应用：{name}。“这个表/当前文档”优先指本轮原有目标，切到浏览器后仍需返回原目标核实。"
            ));
        }
        if let Some(state) = resume.as_ref() {
            if !context.trim().is_empty() {
                context.push('\n');
            }
            context.push_str(&state.context());
        }
        let resume_pending = resume.as_ref().is_some_and(AgentState::needs_verification);
        let verify_first = resume_pending || self.session.journal().needs_recovery_observation();
        if verify_first {
            context.push_str("\n历史动作尚未核验。只执行本轮目标，不重放历史操作。写入前先用 ui_inspect 或 screen_read 核对当前目标。");
        }
        let Some(job) = self.job.as_mut() else { return };
        if let Some(pid) = resume_pid {
            job.pid = pid;
        }
        let (inbox_tx, inbox_rx) = mpsc::channel();
        job.inbox = Some(inbox_tx);
        job.agent = true;
        let desktop_active = job.desktop_active.clone();
        let progress = job.progress.clone();
        job.goal = Some(goal.into());
        self.agent_steps = 0;
        let cancel = job.cancel.clone();
        let task_id = job.task_id;
        let journal = self.session.journal();
        journal.record(
            Some(task_id.get()),
            crate::conversation::session::events::Fact::TaskStarted { goal: goal.into() },
        );

        let startup_pid = job.pid;
        if let Err(reason) = self.persist_session_context_result() {
            return self.complete(Err(reason));
        }
        let screen = screen_frame().size;
        let profile = self.profile.clone();
        let tx = self.tx.clone();
        let id = self.session.revision;
        let goal = goal.to_owned();
        self.add("智能体 · 任务", &goal);
        if let Some(state) = resume.as_ref() {
            self.add("继续任务", &state.summary());
        }
        {
            let model = self.profile.model.clone();
            self.transcript.borrow_mut().start_busy(&model);
        }
        set(self.status, "智能体正在分析并执行…");
        self.task_activity = "正在分析任务".into();
        std::thread::spawn(move || {
            let usage = std::sync::Arc::new(std::sync::Mutex::new(crate::services::model::Usage::default()));
            let bridge_profile = profile.clone();
            let mut brain = ProfileBrain {
                cancel: cancel.clone(),
                profile,
                usage: usage.clone(),
                prefer_stream: true,
                task_id,
            };
            let mut bridge = AgentBridge {
                view: None,
                focus_watch: None,
                model_observation: None,
                open_presentation: false,
                has_model_turn: false,
                ever_action_ready: false,
                revision: 0,
                pending: resume_pending,
                desktop_active,
                tx: tx.clone(),
                id,
                task_id,
                cancel: cancel.clone(),
                pid: startup_pid,
                screen,
                screen_lock_probe: || unsafe { navigation::screen_locked() },
                profile: bridge_profile,
                failures: std::collections::HashMap::new(),
                screen_tasks: 0,
                screen_reads: 0,
                scroll_after: None,
                last_screen: None,
                prefetch: None,
                stagnant_scroll: None,
                last_type_verified: false,
                last_call_dispatched: false,
                last_plan_verified: false,
                last_action_receipt: None,
                write_protection: None,
                progress: progress.clone(),
                resume_guard: verify_first,
                approved: resume.as_ref().and_then(|state| state.approval.clone()),
                draft: None,
                risk_dialog: false,
                binding: None,
                needs_rebind: false,
                usage: usage.clone(),
            };
            let mut log = |kind: &str, detail: &str| {
                let _ = tx.send(Event::AgentLog(id, kind.to_owned(), detail.to_owned()));
            };
            let timing = crate::diagnostics::performance::Span::new("agent_task");
            timing.record("begin", serde_json::json!({"task_id":id, "job_id":task_id.get()}));
            let result = {
                let mut recorded_brain = crate::harness::RecordedBrain {
                    inner: &mut brain,
                    journal: journal.clone(),
                    task: task_id.get(),
                };
                let mut flush = |scope: &Cancel| {
                    let (reply, result) = mpsc::channel();
                    tx.send(Event::SessionCheckpoint(id, scope.clone(), reply))
                        .map_err(|_| "界面通道已关闭".to_owned())?;
                    let started = Instant::now();
                    loop {
                        scope.check()?;
                        match result.recv_timeout(std::time::Duration::from_millis(20)) {
                            Ok(result) => return result,
                            Err(mpsc::RecvTimeoutError::Timeout) if started.elapsed().as_secs() < 10 => {}
                            _ => return Err("会话检查点未确认，本步工具未执行".into()),
                        }
                    }
                };
                let mut recorded_tools = crate::harness::RecordedTools {
                    flush: Some(&mut flush),
                    dispatched: Some(false),
                    inner: &mut bridge,
                    journal: journal.clone(),
                    task: task_id.get(),
                };
                crate::harness::run_report(
                    &mut recorded_brain,
                    &mut recorded_tools,
                    &goal,
                    Some(&context),
                    &cancel,
                    &mut || inbox_rx.try_recv().ok(),
                    &mut log,
                )
            };
            let cancelled = cancel.is_stopped();
            let status = result
                .as_ref()
                .map_or(if cancelled { "cancelled" } else { "failed" }, |answer| {
                    answer.outcome.code()
                });
            timing.record(
                "complete",
                serde_json::json!({
                    "task_id": id, "status": status, "ok": status == "completed",
                    "partial": status == "partial", "cancelled": cancelled
                }),
            );
            bridge.desktop_active.store(false, Ordering::Release);
            if let Ok(total) = usage.lock() {
                let _ = tx.send(Event::Usage(id, total.prompt, total.completion));
            }
            let _ = tx.send(Event::AgentCompleted(id, result));
        });
    }
    pub(in crate::native) unsafe fn literal(&mut self, op: Op, label: String) {
        self.begin_job();
        if let Some(job) = self.job.as_mut() {
            job.goal = Some(label.clone());
        }
        match Plan::literal(op, label) {
            Ok(plan) => self.start_plan(plan),
            Err(e) => self.complete(Err(e)),
        }
    }
    // Exercise a side-effecting plan end to end without any gateway.
    pub(in crate::native) unsafe fn check_proposal(&mut self) {
        self.begin_job();
        let p = Plan::parse_for(r#"[{"op":"press","label":"预览"}]"#, "点击预览").unwrap();
        assert!(p.needs_review());
        let demo = self.demo.active;
        self.demo.active = true;
        set(self.demo.result, "");
        self.review_plan(p);
        assert!(self.job.is_some() && self.switching.is_none());
        let enabled: Bool = msg_send![self.confirm, isEnabled];
        assert!(!enabled.as_bool(), "confirmation must stay automatic");
        let start = Instant::now();
        while self.job.is_some() && start.elapsed().as_secs() < 4 {
            self.tick();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.demo.active = demo;
        assert_eq!(text(self.demo.result), "预览完成");
        println!("model fixture: side-effecting plan executed without confirmation");
    }
    pub(in crate::native) unsafe fn start_plan(&mut self, plan: Plan) {
        let Some(job) = self.job.as_mut() else { return };
        if !self.demo.active && !plan.starts_with_switch() && (job.pid <= 0 || job.pid == std::process::id() as i32) {
            return self.complete(Err("请先切换到目标应用，再唤起面板".into()));
        }
        if self.demo.active && plan.requires_desktop() {
            return self.complete(Err("请退出练习后再启动应用、切换、标注或填写字段".into()));
        }
        if !self.demo.active
            && ((plan.requires_ax()
                && !controls::ax_ready()
                && !(plan.guide_label().is_some() && self.video.is_some()))
                || (plan.needs_video() && self.video.is_none()))
        {
            let pid = job.pid;
            self.job = None;
            self.duplex.set_task(false);
            if plan.pilot() && controls::ax_ready() && video::allowed() {
                self.access.pending = Some(permissions::Pending::Plan(plan, pid));
                return self.continue_access();
            }
            self.add("等待授权", &plan.summary());
            return self.show_access(Some(permissions::Pending::Plan(plan, pid)));
        }
        if !self.demo.active {
            job.fallback = plan.guide_label();
        }
        job.plan = Some(plan.clone());
        let pid = job.pid;
        let cancel = job.cancel.clone();
        let id = self.session.revision;
        let tx = self.tx.clone();
        let demo = self.demo.active;
        let screen = screen_frame().size;
        let source = if plan.starts_with_switch() {
            "跨应用".into()
        } else if demo {
            "练习窗口".to_string()
        } else {
            let Some(name) = navigation::running_name(pid) else {
                return self.complete(Err("[BLOCKED_APP_NOT_FOUND] 目标应用已退出".into()));
            };
            name
        };
        let digest_query = if plan.last().op == Op::Digest {
            match plan.digest_query().or_else(|| self.last_search.clone()) {
                Some(q) if !q.trim().is_empty() => Some(q),
                _ => {
                    return self.complete(Err(
                        "我还没有可整理的搜索内容，请先说「搜索一下 关键词」，再把内容整理到桌面".into(),
                    ));
                }
            }
        } else {
            None
        };
        if let Some(query) = digest_query.as_deref() {
            self.add("联网检索", &format!("正在检索「{query}」的搜索结果并在本机整理"));
        }
        self.add(&format!("计划 · {source}"), &plan.summary());
        let mut guard = if plan.requires_action_slot() {
            if let Err(error) = cancel.begin_tool_plan() {
                return self.complete(Err(error));
            }
            let lease = match cancel.begin_action() {
                Ok(lease) => lease,
                Err(error) => return self.complete(Err(error)),
            };
            match ActionGuard::new(&cancel, lease) {
                Ok(guard) => Some(guard),
                Err(error) => {
                    let _ = cancel.release_action(lease);
                    return self.complete(Err(error));
                }
            }
        } else {
            if let Err(error) = cancel.begin_readonly_plan() {
                return self.complete(Err(error));
            }
            None
        };
        let lease = guard.as_ref().and_then(|guard| guard.lease().ok());
        let profile = self.profile.clone();
        std::thread::spawn(move || {
            let send = |notice| {
                let _ = tx.send(Event::Notice(id, notice));
            };
            let result = if plan.last().op == Op::Shortcut {
                match lease {
                    Some(lease) => controls::pilot::key_step(pid, screen, &plan.last().label, &cancel, lease, send),
                    None => Err("按键计划缺少动作票据".into()),
                }
            } else if let Some(query) = digest_query {
                let mut d = controls::Ax::new(pid, tx.clone(), id, screen);
                let outcome = (|| -> Result<String, String> {
                    if let Some(lead) = plan.before_digest() {
                        objc2::rc::autoreleasepool(|_| task::run(&mut d, lead, &cancel, send))?;
                    }
                    cancel.check()?;
                    let instruction = plan.last().text.clone().unwrap_or_default();
                    let draft = crate::services::model::block_on(crate::services::research::digest(
                        &profile,
                        &query,
                        &instruction,
                        &cancel,
                    ))?;
                    let doc = Plan::document(draft)?;
                    // The lead plan advanced the shared progress counter; a
                    // separate document plan starts from zero again while
                    // keeping any concurrent stop intact.
                    cancel.begin_shared_plan()?;
                    objc2::rc::autoreleasepool(|_| task::run(&mut d, doc, &cancel, send))
                })();
                outcome.map(|s| format!("已把「{query}」的搜索内容整理并保存到桌面：{s}"))
            } else if plan.pilot() {
                // [open app, assist goal]: bring the app forward with the
                // regular runner, then the on-screen agent drives inside it.
                let goal = plan.last().text.clone().unwrap_or_default();
                let image = plan.last().label == "看图操作";
                match plan.before_assist() {
                    Some(lead) => {
                        let mut d = controls::Ax::new(pid, tx.clone(), id, screen);
                        match objc2::rc::autoreleasepool(|_| task::run(&mut d, lead, &cancel, send)) {
                            Ok(_) => match lease {
                                Some(lease) => controls::pilot::run(
                                    active(),
                                    screen,
                                    profile,
                                    &goal,
                                    controls::pilot::Mode {
                                        image,
                                        read_only: false,
                                        single_action: false,
                                    },
                                    &cancel,
                                    lease,
                                    send,
                                ),
                                None => Err("看屏计划缺少动作票据".into()),
                            },
                            Err(e) => Err(e),
                        }
                    }
                    None => match lease {
                        Some(lease) => controls::pilot::run(
                            pid,
                            screen,
                            profile,
                            &goal,
                            controls::pilot::Mode {
                                image,
                                read_only: false,
                                single_action: false,
                            },
                            &cancel,
                            lease,
                            send,
                        ),
                        None => Err("看屏计划缺少动作票据".into()),
                    },
                }
            } else if demo {
                task::run(&mut practice::Demo(tx.clone()), plan, &cancel, send)
            } else {
                task::run(&mut controls::Ax::new(pid, tx.clone(), id, screen), plan, &cancel, send)
            };
            if let Some(guard) = guard.as_mut() {
                let outcome = if result.is_ok() {
                    ActionOutcome::Succeeded
                } else if cancel.is_unknown() || cancel.current_dispatched() {
                    ActionOutcome::Unknown
                } else {
                    ActionOutcome::Failed
                };
                let _ = guard.finish_preserving_terminal(outcome, None);
            }
            let _ = tx.send(Event::Completed(id, result));
        });
    }
}
