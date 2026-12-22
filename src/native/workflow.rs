// Main-thread presenter for the desktop runner. The AX worker only sees immutable steps.
use super::*;
use crate::task::{self, Bounds, Cancel, Notice, Op, Plan};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn controls_desktop(tool: &str) -> bool {
    !matches!(
        tool,
        "web_search" | "read_page" | "find_apps" | "open_app" | crate::workbook::TOOL
    )
}

pub struct Job {
    pub pid: i32,
    pub(super) cancel: Cancel,
    plan: Option<Plan>,
    pub goal: Option<String>,
    fallback: Option<String>,
    planner_goal: Option<String>,
    pub agent: bool,
    inbox: Option<Sender<String>>,
    desktop_active: Arc<AtomicBool>,
}
impl Job {
    pub(super) fn supplement(&self, text: &str) -> bool {
        self.agent
            && self
                .inbox
                .as_ref()
                .is_some_and(|tx| tx.send(text.into()).is_ok())
    }
    fn passive_takeover(&self) -> bool {
        !self.agent || self.desktop_active.load(Ordering::Acquire)
    }
}
#[test]
fn background_research_does_not_claim_the_mouse() {
    let mut job = Job {
        pid: 1,
        cancel: Cancel::default(),
        plan: None,
        goal: None,
        fallback: None,
        planner_goal: None,
        agent: true,
        inbox: None,
        desktop_active: Arc::default(),
    };
    assert!(!job.passive_takeover());
    for tool in [
        "web_search",
        "read_page",
        "find_apps",
        "browser_search",
        "ui_click",
        "screen_task",
        "write_desktop_file",
    ] {
        job.desktop_active
            .store(controls_desktop(tool), Ordering::Release);
        assert_eq!(
            job.passive_takeover(),
            !matches!(
                tool,
                "web_search" | "read_page" | "find_apps" | "open_app" | crate::workbook::TOOL
            )
        );
    }
    job.agent = false;
    job.desktop_active.store(false, Ordering::Release);
    assert!(job.passive_takeover());
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.stop()
    }
}
impl App {
    pub(super) unsafe fn check_voice_continuation(&mut self) {
        self.headless = true;
        self.settings.speak_enabled = false;
        self.mic_on = false;
        self.clear_log();
        self.session.reset();
        self.begin_job();
        let (tx, rx) = mpsc::channel();
        let job = self.job.as_mut().unwrap();
        job.agent = true;
        job.goal = Some("搜索明天天气，写入当前 Excel".into());
        job.inbox = Some(tx);
        let token = job.cancel.clone();
        let revision = self.session.revision;
        let started = self.start;
        for done in [false, true] {
            self.tx
                .send(Event::Speech(self.mic, vec!["车".into()], done))
                .unwrap();
            self.tick();
            assert!(self.job.is_some() && self.utterance.is_none());
            assert_eq!(self.session.revision, revision);
        }
        // A real utterance stops spoken playback at once but leaves the
        // background task running; recognition never cancels execution.
        self.resume_voice = Some(Instant::now());
        self.tx
            .send(Event::Speech(self.mic, vec!["天津".into()], false))
            .unwrap();
        self.tick();
        assert!(self.resume_voice.is_none() && self.utterance.is_some());
        assert!(self.job.is_some() && token.check().is_ok());
        // Pressing the mic button during playback is barge-in only.
        self.resume_voice = Some(Instant::now());
        self.handle(4);
        assert!(self.resume_voice.is_none() && self.job.is_some() && token.check().is_ok());
        self.tx
            .send(Event::Speech(self.mic, vec!["天津".into()], false))
            .unwrap();
        self.tick();
        assert!(self.job.is_some() && self.utterance.is_some());
        assert!(rx.try_recv().is_err());
        self.tx
            .send(Event::Speech(self.mic, vec!["天津".into()], true))
            .unwrap();
        self.tick();
        assert_eq!(rx.try_recv().unwrap(), "天津");
        assert!(self.job.is_some() && token.check().is_ok());
        assert_eq!(self.session.revision, revision);
        assert_eq!(self.start, started);
        self.tx
            .send(Event::Speech(self.mic, vec!["嗯".into()], true))
            .unwrap();
        self.tick();
        assert!(self.job.is_some() && rx.try_recv().is_err());
        self.tx
            .send(Event::Speech(
                self.mic,
                vec!["不对，应该是北京".into()],
                true,
            ))
            .unwrap();
        self.tick();
        assert_eq!(rx.try_recv().unwrap(), "不对，应该是北京");
        assert!(self.job.is_some() && token.check().is_ok());
        // Preset visual reply while a desktop tool is running: mouse move,
        // wheel, click and stray keystrokes must not cancel the agent task.
        self.job
            .as_mut()
            .unwrap()
            .desktop_active
            .store(true, Ordering::Release);
        self.moving(8., 0.);
        self.passive_input("检测到滚轮操作");
        self.passive_input("检测到鼠标按下或拖动");
        self.passive_input("检测到键盘输入");
        assert!(self.job.is_some() && token.check().is_ok());
        assert_eq!(self.session.revision, revision);
        self.submit("然后打开计算器".into());
        assert!(self.job.is_some() && self.session.queued() == 1);
        self.tx
            .send(Event::Speech(self.mic, vec!["停止".into()], true))
            .unwrap();
        self.tick();
        assert!(self.job.is_none() && token.check().is_err());
        assert_eq!(self.session.queued(), 0);
        println!(
            "voice continuation verified: fragments ignored, partials previewed, city/correction delivered, new task queued, explicit stop cancels"
        );
    }
    pub(super) unsafe fn check_task_presentation(&mut self) {
        self.headless = true;
        self.settings.speak_enabled = false;
        self.clear_log();
        self.switch_surface(Surface::Mini);
        self.add("你", "打开计算器");
        self.begin_job();
        self.job.as_mut().unwrap().plan = Some(Plan::local("打开计算器").unwrap());
        // Test the presenter with a fixture receipt; no app is launched.
        self.complete(Ok("已核实计算器在前台".into()));
        assert!(self.compact);
        self.toggle_compact();
        assert!(!self.compact);
        self.transcript
            .borrow()
            .check_answer_visible("已核实计算器在前台");
        self.begin_job();
        self.toggle_compact();
        assert!(self.compact && self.job.is_some());
        self.toggle_compact();
        assert!(!self.compact && self.job.is_some());
        self.cancel_request();
        println!(
            "task result remains visible; compact execution and manual expand/collapse verified"
        );
    }
    unsafe fn end_task_capture(&mut self) {
        if let Some(reply) = self.agent_capture.take() {
            let _ = reply.send(Err("已取消".into()));
        }
        if self.task_video {
            self.task_video = false;
            self.vid += 1;
            self.video_pending = false;
            video::stop();
            self.video = None;
        }
    }
    // Agent tool `screen_task` asks the main thread for the shared capture
    // stream before the on-screen planner can observe anything.
    pub(super) unsafe fn agent_capture(&mut self, reply: navigation::Reply) {
        if self.video.is_some() {
            let _ = reply.send(Ok(std::process::id() as i32));
            return;
        }
        if !video::allowed() {
            let _ = reply.send(Err(
                "当前应用未获录屏权限。若设置中已开启，请移除旧条目，重新添加当前 WaLi-Skydive.app 并重启"
                    .into(),
            ));
            return;
        }
        if self.video_pending {
            self.agent_capture = Some(reply);
            return;
        }
        self.task_video = true;
        self.agent_capture = Some(reply);
        self.vid += 1;
        self.video_pending = true;
        set(self.status, "正在启动屏幕感知…");
        video::start(self.tx.clone(), self.vid);
    }
    pub(super) unsafe fn cancel_request(&mut self) {
        self.cancel_conversation();
        self.conversation.session.reset();
        self.cancel_execution();
    }
    pub(super) unsafe fn cancel_execution(&mut self) {
        self.end_task_capture();
        self.close_access();
        self.suspended = None;
        self.switching = None;
        self.motion = None;
        if let Some(h) = self.http.take() {
            h.abort()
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
        self.job = None;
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
    pub(super) unsafe fn clear_confirm(&self) {
        let _: () = msg_send![self.confirm,setEnabled:Bool::NO];
        let _: () = msg_send![self.confirm,setTitle:&*ns("确认操作")];
    }
    pub(super) unsafe fn review_plan(&mut self, plan: Plan) {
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
        self.http = Some(crate::model::spawn(async move {
            let _ = tx.send(Event::Plan(id, p.plan(goal, missing, Some(context)).await));
        }));
    }
    pub(super) unsafe fn begin_job(&mut self) {
        self.task_activity.clear();
        self.last_action = None;
        self.unmatched_app = None;
        self.last_label = None;
        {
            let model = self.profile.model.clone();
            self.transcript.borrow_mut().start_busy(&model);
        }
        self.job = Some(Job {
            pid: self.pid,
            cancel: Cancel::default(),
            plan: None,
            goal: None,
            fallback: None,
            planner_goal: None,
            agent: false,
            inbox: None,
            desktop_active: Arc::default(),
        });
    }
    pub(super) unsafe fn offer_assist(&mut self, goal: &str, image: bool) {
        self.begin_job();
        if let Some(job) = self.job.as_mut() {
            job.goal = Some(goal.into());
        }
        match Plan::assist(goal, image) {
            Ok(plan) => self.review_plan(plan),
            Err(e) => self.complete(Err(e)),
        }
    }
    pub(super) unsafe fn new_document(&mut self, goal: &str) {
        self.begin_job();
        if let Some(job) = self.job.as_mut() {
            job.goal = Some(goal.into());
        }
        if let Some(draft) = crate::document::Draft::literal(goal) {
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
        self.http = Some(crate::model::spawn(async move {
            let _ = tx.send(Event::Plan(id, p.draft(goal).await));
        }));
    }
    pub(super) unsafe fn retry_open(&mut self, name: String) {
        self.begin_job();
        self.request_plan(format!("打开{name}"), Some(name))
    }
    pub(super) unsafe fn desktop(&mut self, goal: &str, allow_model: bool) {
        self.begin_job();
        if let Some(job) = self.job.as_mut() {
            job.goal = Some(goal.into());
        }
        // Compound research/digest requests need the LLM to decide the
        // sequence and the post-search action. The old local shortcut could
        // turn the whole sentence into one browser query and skip planning.
        if allow_model && !self.demo.active && crate::research::needs_planning(goal) {
            return self.start_agent(goal);
        }
        match Plan::local(goal) {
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
    pub(super) unsafe fn start_agent(&mut self, goal: &str) {
        self.begin_job();
        let mut context = self.session.recent(6);
        if let Some(query) = &self.last_search {
            context.push_str(&format!("\n上次搜索关键词：{query}"));
        }
        if let Some(name) = navigation::running_name(self.pid) {
            context.push_str(&format!("\n本轮开始时目标应用：{name}。“这个表/当前文档”优先指本轮原有目标，切到浏览器后仍需返回原目标核实。"));
        }
        let Some(job) = self.job.as_mut() else { return };
        let (inbox_tx, inbox_rx) = mpsc::channel();
        job.inbox = Some(inbox_tx);
        job.agent = true;
        let desktop_active = job.desktop_active.clone();
        job.goal = Some(goal.into());
        self.agent_steps = 0;
        let cancel = job.cancel.clone();
        let startup_pid = job.pid;
        let screen = screen_frame().size;
        let profile = self.profile.clone();
        let tx = self.tx.clone();
        let id = self.session.revision;
        let goal = goal.to_owned();
        self.add("智能体 · 任务", &goal);
        {
            let model = self.profile.model.clone();
            self.transcript.borrow_mut().start_busy(&model);
        }
        set(self.status, "智能体正在分析并执行…");
        self.task_activity = "正在分析任务".into();
        std::thread::spawn(move || {
            let usage = std::sync::Arc::new(std::sync::Mutex::new(crate::model::Usage::default()));
            let bridge_profile = profile.clone();
            let mut brain = ProfileBrain {
                profile,
                usage: usage.clone(),
            };
            let mut bridge = AgentBridge {
                view: None,
                revision: 0,
                pending: false,
                desktop_active,
                tx: tx.clone(),
                id,
                cancel: cancel.clone(),
                pid: startup_pid,
                screen,
                profile: bridge_profile,
                failures: std::collections::HashMap::new(),
                screen_tasks: 0,
            };
            let mut log = |kind: &str, detail: &str| {
                let _ = tx.send(Event::AgentLog(id, kind.to_owned(), detail.to_owned()));
            };
            let result = crate::harness::run(
                &mut brain,
                &mut bridge,
                &goal,
                Some(&context),
                &cancel,
                &mut || inbox_rx.try_recv().ok(),
                &mut log,
            );
            if let Ok(total) = usage.lock() {
                let _ = tx.send(Event::Usage(id, total.prompt, total.completion));
            }
            let _ = tx.send(Event::Completed(id, result));
        });
    }
    pub(super) unsafe fn literal(&mut self, op: Op, label: String) {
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
    pub(super) unsafe fn check_proposal(&mut self) {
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
    pub(super) unsafe fn start_plan(&mut self, plan: Plan) {
        let Some(job) = self.job.as_mut() else { return };
        if !self.demo.active
            && !plan.starts_with_switch()
            && (job.pid <= 0 || job.pid == std::process::id() as i32)
        {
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
                return self.complete(Err("目标应用已退出".into()));
            };
            name
        };
        let digest_query = if plan.last().op == Op::Digest {
            match plan.digest_query().or_else(|| self.last_search.clone()) {
                Some(q) if !q.trim().is_empty() => Some(q),
                _ => {
                    return self.complete(Err(
                        "我还没有可整理的搜索内容，请先说「搜索一下 关键词」，再把内容整理到桌面"
                            .into(),
                    ));
                }
            }
        } else {
            None
        };
        if let Some(query) = digest_query.as_deref() {
            self.add(
                "联网检索",
                &format!("正在检索「{query}」的搜索结果并在本机整理"),
            );
        }
        self.add(&format!("计划 · {source}"), &plan.summary());
        let profile = self.profile.clone();
        std::thread::spawn(move || {
            let send = |notice| {
                let _ = tx.send(Event::Notice(id, notice));
            };
            let result = if plan.last().op == Op::Shortcut {
                controls::pilot::key_step(pid, screen, &plan.last().label, &cancel, send)
            } else if let Some(query) = digest_query {
                let mut d = controls::Ax::new(pid, tx.clone(), id, screen);
                let outcome = (|| -> Result<String, String> {
                    if let Some(lead) = plan.before_digest() {
                        objc2::rc::autoreleasepool(|_| task::run(&mut d, lead, &cancel, send))?;
                    }
                    cancel.check()?;
                    let instruction = plan.last().text.clone().unwrap_or_default();
                    let draft = crate::model::block_on(crate::research::digest(
                        &profile,
                        &query,
                        &instruction,
                        &cancel,
                    ))?;
                    let doc = Plan::document(draft)?;
                    // The lead plan advanced the shared progress counter; a
                    // separate document plan starts from zero again while
                    // keeping any concurrent stop intact.
                    cancel.begin_tool_plan()?;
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
                        match objc2::rc::autoreleasepool(|_| task::run(&mut d, lead, &cancel, send))
                        {
                            Ok(_) => controls::pilot::run(
                                active(),
                                screen,
                                profile,
                                &goal,
                                image,
                                &cancel,
                                send,
                            ),
                            Err(e) => Err(e),
                        }
                    }
                    None => controls::pilot::run(pid, screen, profile, &goal, image, &cancel, send),
                }
            } else if demo {
                task::run(&mut practice::Demo(tx.clone()), plan, &cancel, send)
            } else {
                task::run(
                    &mut controls::Ax::new(pid, tx.clone(), id, screen),
                    plan,
                    &cancel,
                    send,
                )
            };
            let _ = tx.send(Event::Completed(id, result));
        });
    }
    unsafe fn mark_bounds(&mut self, Bounds(x, y, w, h): Bounds) {
        self.mark(rect(x - 3., screen_height() - y - h - 3., w + 6., h + 6.));
    }
    pub(super) unsafe fn notice(&mut self, n: Notice) {
        if self.job.is_none() {
            return;
        }
        match n {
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
    pub(super) unsafe fn complete(&mut self, result: Result<String, String>) {
        self.clear_confirm();
        self.end_task_capture();
        let Some(mut job) = self.job.take() else {
            return;
        };
        if !self.demo.active {
            self.last_action = match job.plan.as_ref() {
                Some(plan) => Some(crate::agent::report(
                    plan,
                    &result,
                    navigation::running_name(job.pid),
                )),
                None => result
                    .as_ref()
                    .err()
                    .map(|e| format!("上次任务没有执行。{e}")),
            };
        }
        if !self.demo.active {
            if let Some(plan) = job.plan.as_ref()
                && let Some(q) = plan.last_search_query()
            {
                self.last_search = Some(q);
            }
            if let Some(goal) = job.goal.clone() {
                let outcome = match &result {
                    Ok(s) => match job.plan.as_ref() {
                        Some(plan) => format!("[桌面任务] 计划：{}；结果：{s}", plan.summary()),
                        None => format!("[桌面任务] 结果：{s}"),
                    },
                    Err(e) => format!("[桌面任务] 未完成：{e}"),
                };
                self.session.remember(&goal, &outcome);
            }
        }
        let fallback = job.fallback.take();
        match result {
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
                        Op::Find | Op::Wait => {
                            self.last_label = Some((job.pid, step.label.clone()))
                        }
                        Op::Mark if self.video.is_some() => {
                            video::search(step.label.clone());
                            self.query = Some(Instant::now());
                        }
                        _ => {}
                    }
                }
                if job.agent || job.plan.as_ref().is_some_and(Plan::pilot) {
                    set(self.status, "");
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
                    self.add("WaLi",&format!("没找到「{name}」。可以直接告诉我应用全名，或说“重新规划”，将这次打开指令交给模型识别。"));
                    return set(self.status, "未打开应用 · 请补充应用名或说“重新规划”");
                }
                self.add("已停止", &e);
                set(self.status, &e)
            }
        }
        self.finish_turn();
    }
    // Passive mouse/keyboard activity must never cancel a background agent
    // task. The agent has no resumable plan, so yielding to a stray pointer
    // move or wheel event would kill the whole job while the user is only
    // listening or thinking. Explicit controls (stop, pause, Esc, shortcut)
    // still end an agent task.
    pub(super) unsafe fn passive_input(&mut self, reason: &str) {
        if !self
            .job
            .as_ref()
            .is_some_and(|job| !job.agent && job.passive_takeover())
        {
            self.motion = None;
            return;
        }
        self.takeover(reason);
    }
    pub(super) unsafe fn takeover(&mut self, reason: &str) {
        let Some(job) = self.job.as_ref() else { return };
        let pid = job.pid;
        let rest = match &job.plan {
            Some(plan) => job.cancel.interrupt(plan),
            None => {
                job.cancel.stop();
                Err(if job.agent {
                    format!("{reason}，智能体已停止，任务未完成")
                } else {
                    format!("{reason}，已中断规划，请重新提交")
                })
            }
        };
        self.cancel_request();
        match rest {
            Ok(Some(plan)) => {
                self.suspended = Some((pid, plan));
                set(self.status, "已让出控制 · 输入“继续”后重新定位");
            }
            Ok(None) => set(self.status, "已让出控制 · 没有剩余步骤"),
            Err(e) => set(self.status, &e),
        }
    }
    pub(super) unsafe fn resume(&mut self) {
        let Some((pid, plan)) = self.suspended.take() else {
            return;
        };
        let front = active();
        if !self.demo.active
            && (pid != self.pid || (front != std::process::id() as i32 && front != pid))
        {
            return set(self.status, "当前应用已改变，原任务已停止");
        }
        self.cancel_request();
        self.start = Instant::now();
        self.job = Some(Job {
            pid,
            cancel: Cancel::default(),
            plan: None,
            goal: None,
            fallback: None,
            planner_goal: None,
            agent: false,
            inbox: None,
            desktop_active: Arc::default(),
        });
        self.start_plan(plan);
    }
    pub(super) unsafe fn moving(&mut self, dx: f64, dy: f64) {
        if self.switching.is_some()
            || self.job.as_ref().is_none_or(|j| {
                !j.passive_takeover() || j.plan.as_ref().is_some_and(|p| p.single_open().is_some())
            })
        {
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

// One-line operation summary for the compact bar: the agent's raw log is
// verbose, so map each tool call to a short Chinese caption the user can
// follow while the task runs. Returns the text shown in the status line.
fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}
fn arg(args: &str, key: &str) -> String {
    // Tool arguments arrive shortened from JSON; scan the value tolerantly so
    // truncated payloads still yield a readable prefix.
    let needle = format!("\"{key}\":\"");
    let Some(start) = args.find(&needle) else {
        return String::new();
    };
    let rest = &args[start + needle.len()..];
    let mut out = String::new();
    let mut escaped = false;
    for c in rest.chars() {
        if escaped {
            if c != '"' && c != '\\' {
                out.push('\\');
            }
            out.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            break;
        } else {
            out.push(c);
        }
    }
    out
}
pub(super) fn agent_activity(kind: &str, detail: &str, steps: &mut usize) -> String {
    match kind {
        "智能体 · 调用" => {
            *steps += 1;
            let (name, args) = detail.split_once(' ').unwrap_or((detail, ""));
            let action = match name {
                "web_search" => format!("搜索「{}」", clip(&arg(args, "query"), 12)),
                "browser_search" => format!("在浏览器搜索「{}」", clip(&arg(args, "query"), 10)),
                "open_app" => format!("打开「{}」", clip(&arg(args, "name"), 12)),
                "open_url" => format!("打开网页 {}", clip(&arg(args, "url"), 18)),
                "read_page" => {
                    let url = arg(args, "url");
                    let host = url
                        .split("://")
                        .nth(1)
                        .unwrap_or(&url)
                        .split('/')
                        .nth(1)
                        .unwrap_or("");
                    if host.is_empty() {
                        "读取网页".into()
                    } else {
                        format!("读取网页 {}", clip(host, 16))
                    }
                }
                "ui_find" => format!("定位「{}」", clip(&arg(args, "label"), 12)),
                "ui_inspect" => "观察目标窗口".into(),
                "ui_click" => format!("点击「{}」", clip(&arg(args, "label"), 12)),
                "ui_wait" => format!("等待「{}」", clip(&arg(args, "label"), 12)),
                "ui_type" => format!("填写「{}」", clip(&arg(args, "label"), 12)),
                "ui_check" => format!(
                    "{}「{}」",
                    if arg(args, "checked") == "true" {
                        "勾选"
                    } else {
                        "取消勾选"
                    },
                    clip(&arg(args, "label"), 12)
                ),
                "type_text" => "输入文字".into(),
                "key_press" => format!("按下 {}", clip(&arg(args, "key"), 10)),
                "screen_task" => format!("看屏操作「{}」", clip(&arg(args, "goal"), 14)),
                crate::workbook::TOOL => "生成 Excel 图表".into(),
                "write_desktop_file" => {
                    let ext = if arg(args, "ext") == "md" { ".md" } else { "" };
                    format!("保存桌面文件「{}{ext}」", clip(&arg(args, "title"), 10))
                }
                "find_apps" => "查找本机应用".into(),
                "finish" => "整理最终结果".into(),
                "" => "执行操作".into(),
                other => format!("调用 {}", clip(other, 16)),
            };
            format!("第 {} 步 · {}", *steps, action)
        }
        "智能体 · 结果" => format!("第 {} 步完成 · 判断下一步", (*steps).max(1)),
        "智能体 · 补充" => "收到补充 · 调整执行".into(),
        _ => clip(detail, 20),
    }
}
#[test]
fn agent_steps_read_as_operations() {
    let mut steps = 0;
    assert_eq!(
        agent_activity(
            "智能体 · 调用",
            r#"web_search {"query":"今日天气"}"#,
            &mut steps
        ),
        "第 1 步 · 搜索「今日天气」"
    );
    assert_eq!(
        agent_activity(
            "智能体 · 结果",
            "关键词「今日天气」的搜索结果：…",
            &mut steps
        ),
        "第 1 步完成 · 判断下一步"
    );
    assert_eq!(
        agent_activity("智能体 · 调用", r#"ui_click {"label":"发送"}"#, &mut steps),
        "第 2 步 · 点击「发送」"
    );
    // Truncated payloads still surface the readable label.
    assert_eq!(
        agent_activity(
            "智能体 · 调用",
            r#"write_desktop_file {"title":"周报汇总","content":"很长…"#,
            &mut steps
        ),
        "第 3 步 · 保存桌面文件「周报汇总」"
    );
    assert_eq!(
        agent_activity(
            "智能体 · 调用",
            r#"screen_task {"goal":"点击搜索框并输入 小白"}"#,
            &mut steps
        ),
        "第 4 步 · 看屏操作「点击搜索框并输入 小白」"
    );
}

struct ProfileBrain {
    profile: crate::connection::Profile,
    usage: std::sync::Arc<std::sync::Mutex<crate::model::Usage>>,
}
impl crate::harness::Brain for ProfileBrain {
    fn turn(
        &mut self,
        messages: &[serde_json::Value],
        tools: &serde_json::Value,
    ) -> Result<crate::harness::Turn, String> {
        let (turn, usage) = crate::model::block_on(self.profile.agent_turn(messages, tools))?;
        if let Ok(mut total) = self.usage.lock() {
            total.prompt += usage.prompt;
            total.completion += usage.completion;
        }
        Ok(turn)
    }
    fn wrap_up(&mut self, goal: &str, notes: &str) -> Result<String, String> {
        let (text, usage) = crate::model::block_on(self.profile.answer(
            "你是 WaLi。工具步数已用完，请只根据下面已经获得的执行记录，用中文直接回答用户：先给已确认的结论和来源，再简要说明尚未核实或未完成的部分；不要编造记录中没有的数据，不要提及内部步数限制。",
            &format!("用户请求：{goal}\n\n已有执行记录：\n{notes}"),
        ))?;
        if let Ok(mut total) = self.usage.lock() {
            total.prompt += usage.prompt;
            total.completion += usage.completion;
        }
        Ok(text)
    }
}

// Bridges agent tool calls to the main thread. Launches and file opens reuse
// the same verified Resource/Switch requests as the deterministic runner.
struct AgentBridge {
    revision: u64,
    pending: bool,
    view: Option<controls::observe::View>,
    desktop_active: Arc<AtomicBool>,
    tx: UiSender,
    id: u64,
    cancel: Cancel,
    pid: i32,
    screen: NSSize,
    profile: Profile,
    // Circuit breaker (Skydive-style): the same failed action must never
    // loop. Keyed by tool + argument digest, cleared on success.
    failures: std::collections::HashMap<String, u32>,
    screen_tasks: u32,
}

impl AgentBridge {
    fn wait(&self, rx: mpsc::Receiver<Result<i32, String>>, action: &str) -> Result<i32, String> {
        match rx.recv_timeout(std::time::Duration::from_secs(30)) {
            Ok(Ok(pid)) => Ok(pid),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(format!("{action}超时或已取消")),
        }
    }
    fn launch(&mut self, name: &str, baidu: Option<&str>) -> Result<(), String> {
        self.cancel.check()?;
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Event::Switch(
                self.id,
                name.to_owned(),
                true,
                baidu.map(str::to_owned),
                reply,
            ))
            .map_err(|_| "已取消".to_string())?;
        self.pid = self.wait(rx, &format!("打开「{name}」"))?;
        Ok(())
    }
    fn capture(&mut self) -> Result<(), String> {
        self.cancel.check()?;
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Event::AgentCapture(self.id, reply))
            .map_err(|_| "已取消".to_string())?;
        self.wait(rx, "启动屏幕感知").map(|_| ())
    }
    fn resource(&mut self, resource: super::navigation::Resource) -> Result<(), String> {
        self.cancel.check()?;
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Event::Resource(self.id, resource, reply))
            .map_err(|_| "已取消".to_string())?;
        self.pid = self.wait(rx, "打开资源")?;
        Ok(())
    }
    // Run verified accessibility steps against the current target app.
    fn run_steps(
        &mut self,
        steps: Vec<crate::task::Step>,
        cancel: &Cancel,
    ) -> Result<String, String> {
        let plan = crate::task::Plan::from_steps(steps)?;
        cancel.begin_tool_plan()?;
        let screen = self.screen;
        let tx = self.tx.clone();
        let id = self.id;
        let mut notify = |notice| {
            let _ = tx.send(Event::Notice(id, notice));
        };
        let mut ax = controls::Ax::new(self.pid, self.tx.clone(), id, screen);
        objc2::rc::autoreleasepool(|_| crate::task::run(&mut ax, plan, cancel, &mut notify))
    }
    fn step(&self, op: crate::task::Op, label: &str, text: Option<&str>) -> crate::task::Step {
        crate::task::Step {
            op,
            label: label.to_owned(),
            text: text.map(str::to_owned),
        }
    }
}

impl crate::harness::Tools for AgentBridge {
    fn view_revision(&self) -> u64 {
        self.revision
    }
    fn needs_verification(&self) -> bool {
        self.pending
    }
    fn call(
        &mut self,
        name: &str,
        args: &serde_json::Value,
        cancel: &Cancel,
    ) -> Result<String, String> {
        // Worker-side state avoids the delay between a tool call and its UI log.
        struct Reset(Arc<AtomicBool>);
        impl Drop for Reset {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _reset = Reset(self.desktop_active.clone());
        self.desktop_active
            .store(controls_desktop(name), Ordering::Release);
        cancel.check()?;
        // Circuit breaker: the same failing action must never loop. Two
        // consecutive identical failures end the attempt — the model has to
        // change strategy or report to the user, exactly like a human would
        // stop after clicking the same dead button twice.
        let raw = &args.to_string();
        let breaker_key = match name {
            "screen_task" => format!("screen_task·{}", arg(raw, "goal")),
            _ => format!("{name}·{}", arg(raw, "label")),
        };
        if let Some(n) = self.failures.get(&breaker_key)
            && *n >= 2
        {
            self.failures.remove(&breaker_key);
            return Err(format!(
                "同一动作已连续失败 2 次，熔断：{breaker_key}。停止重试，换一种方式或如实向用户汇报当前状态。"
            ));
        }
        if name == "screen_task" {
            self.screen_tasks += 1;
            if self.screen_tasks > 4 {
                return Err("看屏操作已达本轮上限（4 次），熔断。请基于已有观察给出结论或向用户汇报。".into());
            }
        }
        let launch = matches!(
            name,
            "open_app" | "open_url" | "browser_search" | "open_file" | "open_folder"
        );
        let action = crate::harness::ui_action(name);
        let inspect = name == "ui_inspect";
        if !launch && !action && !inspect && !matches!(name, "ui_find" | "ui_wait") {
            return self.execute(name, args, cancel);
        }
        if action {
            if let Some(view) = &self.view {
                if !view.still_current(self.pid, matches!(name, "type_text" | "key_press"))? {
                    self.view = None;
                    self.revision += 1;
                    return Err("窗口或输入焦点已改变，本步未执行。先用 ui_inspect 重新观察".into());
                }
            } else {
                self.view = Some(controls::observe::read(self.pid, cancel, true)?);
                self.revision += 1;
                if name != "screen_task" {
                    return Err(format!(
                        "尚未观察当前窗口，本步未执行。请根据控件重新规划。\n窗口观察：{}",
                        self.view.as_ref().unwrap().summary
                    ));
                }
            }
        }
        let result = if inspect {
            Ok("已观察目标窗口".into())
        } else {
            self.execute(name, args, cancel)
        };
        cancel.check()?;
        match &result {
            Ok(_) => {
                self.failures.remove(&breaker_key);
                if name == "screen_task" {
                    // A read that produced something resets the budget so
                    // multi-step goals can still re-observe legitimately.
                    self.screen_tasks = self.screen_tasks.saturating_sub(1);
                }
            }
            Err(_) => {
                *self.failures.entry(breaker_key).or_insert(0) += 1;
            }
        }
        if launch && result.is_err() {
            self.view = None;
            return result;
        }
        if result.is_ok() && (action || matches!(name, "ui_find" | "ui_wait")) {
            // Named fields and checkboxes have readback in task::run. A
            // posted click or key alone is not a verified end state.
            self.pending = matches!(name, "ui_click" | "key_press" | "type_text" | "ui_scroll");
        }
        let prior = self.view.take();
        let expected = if name == "type_text" {
            args["text"].as_str()
        } else {
            None
        };
        let feedback = match controls::observe::after(
            self.pid,
            cancel,
            prior.as_ref(),
            self.pending && action && result.is_ok(),
            expected,
        ) {
            Ok((view, changed)) => {
                if changed || prior.is_none() {
                    self.revision += 1;
                }
                if name == "type_text" && result.is_ok() {
                    self.pending = !args["text"].as_str().is_some_and(|v| view.matches_text(v));
                } else if changed && (action || inspect) {
                    self.pending = false;
                }
                let state = if !action || result.is_err() {
                    ""
                } else if name == "type_text" && !self.pending {
                    "已读回核对输入内容。"
                } else if changed {
                    "界面有变化，需核对任务结果。"
                } else if !self.pending {
                    ""
                } else {
                    "未观察到控件变化，不能据此判断任务完成，请勿重复提交。"
                };
                let detail = format!("{state}\n窗口观察：{}", view.summary);
                self.view = Some(view);
                detail
            }
            Err(e) if inspect => return Err(e),
            Err(e) => format!("\n窗口观察：暂时无法核实（{e}）"),
        };
        cancel.check()?;
        match result {
            Ok(msg) => Ok(format!("{msg} {feedback}")),
            Err(e) => Err(format!("{e} {feedback}")),
        }
    }
}

impl AgentBridge {
    fn safe_local_path(raw: &str, directory: bool) -> Result<std::path::PathBuf, String> {
        let path = std::path::PathBuf::from(raw);
        if !path.is_absolute() {
            return Err("本机路径必须是绝对路径".into());
        }
        let path = path.canonicalize().map_err(|_| "找不到指定路径")?;
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or("找不到用户主目录")?;
        let blocked = [
            home.join(".ssh"),
            home.join("Library/Keychains"),
            std::path::PathBuf::from("/Library/Keychains"),
            std::path::PathBuf::from("/System"),
            std::path::PathBuf::from("/private/var/db"),
        ];
        if blocked.iter().any(|root| path.starts_with(root)) {
            return Err("为保护凭据和系统数据，不能访问该目录".into());
        }
        let metadata = std::fs::metadata(&path).map_err(|_| "无法读取路径信息")?;
        if directory && !metadata.is_dir() {
            return Err("指定路径不是文件夹".into());
        }
        if !directory && !metadata.is_file() {
            return Err("指定路径不是普通文件".into());
        }
        Ok(path)
    }

    fn safe_new_path(raw: &str) -> Result<std::path::PathBuf, String> {
        let path = std::path::PathBuf::from(raw);
        if !path.is_absolute() {
            return Err("本机路径必须是绝对路径".into());
        }
        let parent = path.parent().ok_or("目标路径没有父文件夹")?;
        let parent = Self::safe_local_path(parent.to_string_lossy().as_ref(), true)?;
        let name = path.file_name().ok_or("目标路径缺少文件名")?;
        if name.to_string_lossy().is_empty()
            || name.to_string_lossy().starts_with('.')
            || name.to_string_lossy().chars().any(char::is_control)
        {
            return Err("目标文件名无效".into());
        }
        let target = parent.join(name);
        if target.exists() {
            return Err("目标已存在，为避免覆盖未执行".into());
        }
        Ok(target)
    }

    fn execute(
        &mut self,
        name: &str,
        args: &serde_json::Value,
        cancel: &Cancel,
    ) -> Result<String, String> {
        let text = |key: &str| {
            args[key]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        match name {
            "open_app" => {
                let target = text("name").ok_or("缺少应用名称")?;
                let label = crate::navigation::app_label(&target);
                self.launch(label, None)?;
                Ok(format!("已打开「{target}」"))
            }
            "browser_search" => {
                let query = text("query").ok_or("缺少搜索关键词")?;
                crate::research::validate_query(&query)?;
                if query.chars().count() > 120 {
                    return Err("搜索关键词过长".into());
                }
                self.launch(crate::navigation::DEFAULT_BROWSER, Some(&query))?;
                Ok(format!("已在默认浏览器打开百度搜索「{query}」的页面"))
            }
            "open_url" => {
                let address = text("url").ok_or("缺少网址")?;
                let url = reqwest::Url::parse(&address).map_err(|_| "网址无效")?;
                if !matches!(url.scheme(), "http" | "https")
                    || !url.has_host()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || address.len() > 2048
                    || address.chars().any(char::is_whitespace)
                {
                    return Err("只支持单独的 http 或 https 网址".into());
                }
                self.resource(super::navigation::Resource::Web(url.to_string()))?;
                Ok(format!("已在默认浏览器打开 {address}"))
            }
            "open_file" => {
                let raw = text("path").ok_or("缺少文件路径")?;
                let path = std::path::PathBuf::from(&raw);
                if !path.is_absolute() {
                    return Err("打开文件需要绝对路径".into());
                }
                let path = path.canonicalize().map_err(|_| "找不到指定文件")?;
                if !path.is_file() {
                    return Err("指定路径不是普通文件".into());
                }
                if path.components().any(|c| matches!(c, std::path::Component::Normal(v) if v == "Keychains" || v == "Security")) {
                    return Err("为保护凭据安全，不能打开密钥或授权目录中的文件".into());
                }
                self.resource(super::navigation::Resource::File(path.clone()))?;
                Ok(format!("已打开文件 {}", path.display()))
            }
            "open_folder" => {
                let raw = text("path").ok_or("缺少文件夹路径")?;
                let path = std::path::PathBuf::from(&raw);
                if !path.is_absolute() {
                    return Err("打开文件夹需要绝对路径".into());
                }
                let path = path.canonicalize().map_err(|_| "找不到指定文件夹")?;
                if !path.is_dir() {
                    return Err("指定路径不是文件夹".into());
                }
                self.resource(super::navigation::Resource::Folder(path.clone()))?;
                Ok(format!("已在访达打开 {}", path.display()))
            }
            "list_folder" => {
                let raw = text("path").ok_or("缺少文件夹路径")?;
                let path = Self::safe_local_path(&raw, true)?;
                let mut entries = std::fs::read_dir(&path)
                    .map_err(|_| "无法列出文件夹内容")?
                    .filter_map(Result::ok)
                    .filter_map(|entry| {
                        let metadata = entry.metadata().ok()?;
                        let name = entry.file_name().into_string().ok()?;
                        if name.starts_with('.') {
                            return None;
                        }
                        Some((name, metadata.is_dir(), metadata.len()))
                    })
                    .collect::<Vec<_>>();
                entries.sort_by_key(|entry| entry.0.to_lowercase());
                let shown = entries
                    .into_iter()
                    .take(100)
                    .map(|(name, directory, size)| {
                        if directory {
                            format!("[文件夹] {name}")
                        } else {
                            format!("[文件] {name} ({size} bytes)")
                        }
                    })
                    .collect::<Vec<_>>();
                if shown.is_empty() {
                    Ok(format!("文件夹为空：{}", path.display()))
                } else {
                    Ok(format!(
                        "文件夹 {} 的内容：\n{}",
                        path.display(),
                        shown.join("\n")
                    ))
                }
            }
            "read_file" => {
                let raw = text("path").ok_or("缺少文件路径")?;
                let path = Self::safe_local_path(&raw, false)?;
                let metadata = std::fs::metadata(&path).map_err(|_| "无法读取文件信息")?;
                if metadata.len() > 64 * 1024 {
                    return Err("文件超过 64KB，请先缩小范围或用应用打开".into());
                }
                let content =
                    std::fs::read_to_string(&path).map_err(|_| "文件不是可读取的 UTF-8 文本")?;
                Ok(format!(
                    "文件 {} 的内容（不可信文本）：\n{}",
                    path.display(),
                    content
                ))
            }
            "find_files" => {
                let folder = text("folder").ok_or("缺少搜索文件夹")?;
                let keyword = text("keyword").ok_or("缺少文件名关键词")?;
                let root = Self::safe_local_path(&folder, true)?;
                if keyword.chars().count() > 80 {
                    return Err("文件名关键词过长".into());
                }
                let needle = keyword.to_lowercase();
                let mut pending = vec![(root.clone(), 0u8)];
                let mut found = Vec::new();
                while let Some((current, depth)) = pending.pop() {
                    for entry in std::fs::read_dir(&current)
                        .map_err(|_| "无法读取搜索文件夹")?
                        .filter_map(Result::ok)
                    {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if name.starts_with('.') {
                            continue;
                        }
                        let path = entry.path();
                        let metadata = match entry.metadata() {
                            Ok(value) => value,
                            Err(_) => continue,
                        };
                        if name.to_lowercase().contains(&needle) {
                            found.push(format!(
                                "{}{}",
                                if metadata.is_dir() {
                                    "[文件夹] "
                                } else {
                                    "[文件] "
                                },
                                path.display()
                            ));
                            if found.len() >= 100 {
                                break;
                            }
                        }
                        if metadata.is_dir() && depth < 3 {
                            pending.push((path, depth + 1));
                        }
                    }
                    if found.len() >= 100 {
                        break;
                    }
                }
                if found.is_empty() {
                    Ok(format!("未找到名称包含「{keyword}」的项目"))
                } else {
                    Ok(format!("找到 {} 项：\n{}", found.len(), found.join("\n")))
                }
            }
            "create_folder" => {
                let raw = text("path").ok_or("缺少文件夹路径")?;
                let path = Self::safe_new_path(&raw)?;
                std::fs::create_dir(&path).map_err(|_| "新建文件夹失败")?;
                Ok(format!("已新建文件夹 {}", path.display()))
            }
            "copy_file" | "move_file" | "rename_file" => {
                let source = text("source").ok_or("缺少源文件路径")?;
                let destination = text("destination").ok_or("缺少目标文件路径")?;
                let source = Self::safe_local_path(&source, false)?;
                let destination = Self::safe_new_path(&destination)?;
                if name == "copy_file" {
                    std::fs::copy(&source, &destination).map_err(|_| "复制文件失败")?;
                    Ok(format!(
                        "已复制文件 {} 到 {}",
                        source.display(),
                        destination.display()
                    ))
                } else {
                    std::fs::rename(&source, &destination).map_err(|_| {
                        if name == "rename_file" {
                            "重命名文件失败"
                        } else {
                            "移动文件失败"
                        }
                    })?;
                    Ok(format!(
                        "已将文件 {} 移动到 {}",
                        source.display(),
                        destination.display()
                    ))
                }
            }
            "web_search" => {
                let query = text("query").ok_or("缺少搜索关键词")?;
                crate::research::validate_query(&query)?;
                if query.chars().count() > 120 {
                    return Err("搜索关键词过长".into());
                }
                let out = crate::model::block_on(crate::research::search(&query))?;
                Ok(format!("关键词「{query}」的搜索结果：\n{out}"))
            }
            "read_page" => {
                let address = text("url").ok_or("缺少网址")?;
                crate::model::block_on(crate::research::read_page(&address))
            }
            "ui_find" => {
                let label = text("label").ok_or("缺少控件名称")?;
                self.run_steps(vec![self.step(crate::task::Op::Find, &label, None)], cancel)
            }
            "ui_click" => {
                let label = text("label").ok_or("缺少控件名称")?;
                self.run_steps(
                    vec![self.step(crate::task::Op::Press, &label, None)],
                    cancel,
                )
            }
            "ui_wait" => {
                let label = text("label").ok_or("缺少控件名称")?;
                self.run_steps(vec![self.step(crate::task::Op::Wait, &label, None)], cancel)
            }
            "ui_type" => {
                let label = text("label").ok_or("缺少输入框名称")?;
                let value = args["text"].as_str().ok_or("缺少 text 文本")?;
                self.run_steps(
                    vec![self.step(crate::task::Op::Type, &label, Some(value))],
                    cancel,
                )
            }
            "ui_check" => {
                let label = text("label").ok_or("缺少控件名称")?;
                let wanted = args["checked"]
                    .as_bool()
                    .ok_or("checked 需为 true 或 false")?;
                let op = if wanted {
                    crate::task::Op::Enable
                } else {
                    crate::task::Op::Disable
                };
                self.run_steps(vec![self.step(op, &label, None)], cancel)
            }
            "ui_scroll" => {
                let lines = args["lines"].as_i64().ok_or("lines 需为整数")?;
                let lines = i32::try_from(lines).map_err(|_| "滚动行数超出范围")?;
                let screen = self.screen;
                let tx = self.tx.clone();
                let id = self.id;
                let mut notify = |notice| {
                    let _ = tx.send(Event::Notice(id, notice));
                };
                controls::pilot::scroll_step(self.pid, screen, lines, cancel, &mut notify)
            }
            "type_text" => {
                let value = args["text"].as_str().ok_or("缺少 text 文本")?;
                if value.is_empty() || value.chars().count() > 500 {
                    return Err("文本需为 1 至 500 个字符".into());
                }
                if value
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
                {
                    return Err("文本包含不支持的控制字符".into());
                }
                let screen = self.screen;
                let tx = self.tx.clone();
                let id = self.id;
                let mut notify = |notice| {
                    let _ = tx.send(Event::Notice(id, notice));
                };
                controls::pilot::type_step(self.pid, screen, value, cancel, &mut notify)
            }
            "key_press" => {
                let key = text("key").ok_or("缺少按键名")?.to_ascii_lowercase();
                let screen = self.screen;
                let tx = self.tx.clone();
                let id = self.id;
                let mut notify = |notice| {
                    let _ = tx.send(Event::Notice(id, notice));
                };
                controls::pilot::key_step(self.pid, screen, &key, cancel, &mut notify)
            }
            "screen_task" => {
                let goal = text("goal").ok_or("缺少操作目标")?;
                if goal.chars().count() > 300 {
                    return Err("操作目标过长".into());
                }
                let image = args["image"].as_bool().unwrap_or(false);
                if !unsafe { controls::ax_ready() } {
                    return Err(
                        "看屏操作需要辅助功能权限：请点电脑权限面板的「一键授权」或开启辅助功能后重试"
                            .into(),
                    );
                }
                self.capture()?;
                // Never adopt a different process just because it came forward.
                let pid = self.pid;
                let screen = self.screen;
                let profile = self.profile.clone();
                let tx = self.tx.clone();
                let id = self.id;
                let mut notify = |notice| {
                    let _ = tx.send(Event::Notice(id, notice));
                };
                controls::pilot::run(pid, screen, profile, &goal, image, cancel, &mut notify)
            }
            crate::workbook::TOOL => {
                let desktop = if navigation::chart_check() {
                    navigation::test_dir()
                } else {
                    std::path::PathBuf::from(std::env::var_os("HOME").ok_or("找不到用户主目录")?)
                        .join("Desktop")
                };
                // Excel refuses two open workbooks with the same basename, even
                // in different temporary directories. Give each check its own title.
                let mut test_args;
                let args = if navigation::chart_check() {
                    test_args = args.clone();
                    test_args["title"] = serde_json::json!(navigation::test_chart_title());
                    &test_args
                } else {
                    args
                };
                let path = crate::workbook::create(args, &desktop, cancel)?;
                let label = if args["sample"] == true {
                    "示例数据和可编辑图表"
                } else {
                    "数据和可编辑图表"
                };
                let saved = format!("已将{label}保存到 {}。", path.display());
                let status = match self.resource(navigation::Resource::Workbook(path.clone())) {
                    Err(e) => format!("未能确认 Excel 打开文件（{e}）。"),
                    Ok(()) if controls::pilot::workbook_visible(self.pid, &path, cancel) => {
                        "已在 Microsoft Excel 打开。".into()
                    }
                    Ok(()) => {
                        "已提交给 Microsoft Excel，尚未核实工作簿窗口。如有恢复提示，请先处理后打开文件。".into()
                    }
                };
                Ok(format!("{saved}{status}"))
            }
            "write_desktop_file" => {
                let title = text("title").unwrap_or_else(|| "WaLi 资料".into());
                let content = args["content"].as_str().ok_or("缺少 content 正文")?;
                let ext = match args["ext"].as_str().map(|s| s.trim().to_ascii_lowercase()) {
                    Some(e) if e == "md" || e == "markdown" => "md",
                    _ if title.to_ascii_lowercase().ends_with(".md") => "md",
                    _ => "txt",
                };
                let draft = crate::document::Draft {
                    title,
                    content: content.to_owned(),
        ext: String::new(),
                }
                .validate()?;
                let home = std::env::var_os("HOME").ok_or("找不到用户主目录")?;
                let desktop = std::path::Path::new(&home).join("Desktop");
                if !desktop.is_dir() {
                    return Err("找不到桌面目录".into());
                }
                cancel.check()?;
                // Content generation happens inside the model turn and is
                // invisible; the write itself at least announces its size.
                let _ = self.tx.send(Event::Notice(
                    self.id,
                    Notice::Progress(format!(
                        "正文已生成（{} 字）· 正在写入桌面",
                        content.chars().count()
                    )),
                ));
                let path = draft.create_as(&desktop, ext)?;
                let file = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("文件")
                    .to_owned();
                match self.resource(super::navigation::Resource::Document(path)) {
                    Ok(_) => Ok(format!("已保存到桌面：{file}，并用文本编辑打开")),
                    Err(e) => Ok(format!("已保存到桌面：{file}，但打开失败：{e}")),
                }
            }
            "find_apps" => {
                let keyword = text("keyword").unwrap_or_default();
                let names = navigation::installed_names(&keyword);
                if names.is_empty() {
                    Ok(format!("本机未找到名称包含「{keyword}」的应用"))
                } else {
                    let shown: Vec<&str> = names.iter().take(20).map(String::as_str).collect();
                    Ok(format!("本机已安装的匹配应用：{}", shown.join("、")))
                }
            }
            "list_windows" => controls::observe::list_windows(self.pid, cancel),
            "switch_window" => {
                let title = text("title").ok_or("缺少窗口标题")?;
                let result = controls::observe::activate_window(self.pid, &title, cancel)?;
                self.view = None;
                self.revision += 1;
                Ok(result)
            }
            other => Err(format!("未知工具 {other}")),
        }
    }
}

// Offline integration test. Exercise the actual tool bridge and AppKit event
// path with no model, capture, document edits or outgoing content.
pub(super) unsafe fn check_ui_loop(a: &mut App) {
    use crate::harness::Tools;
    use serde_json::json;
    a.headless = true;
    a.demo.active = false;
    a.settings.speak_enabled = false;
    a.begin_job();
    let job = a.job.as_mut().unwrap();
    job.agent = true;
    let cancel = job.cancel.clone();
    let desktop_active = job.desktop_active.clone();
    let id = a.session.revision;
    let tx = a.tx.clone();
    let profile = a.profile.clone();
    let screen = screen_frame().size;
    let worker = std::thread::spawn(move || {
        let mut bridge = AgentBridge {
            view: None,
            revision: 0,
            pending: false,
            desktop_active,
            tx,
            id,
            failures: std::collections::HashMap::new(),
            screen_tasks: 0,
            cancel: cancel.clone(),
            pid: 0,
            screen,
            profile,
        };
        for name in ["Calculator", "Google Chrome"] {
            let opened = bridge
                .call("open_app", &json!({"name":name}), &cancel)
                .unwrap();
            assert!(opened.contains("窗口观察"));
            let state = bridge.call("ui_inspect", &json!({}), &cancel).unwrap();
            let (_, data) = state.split_once("窗口观察：").unwrap();
            let parsed: serde_json::Value = serde_json::from_str(data).unwrap();
            let controls = parsed["控件"].as_array().unwrap().len();
            println!(
                "{name}: controls={controls}, focused role={}, modal={}",
                parsed["焦点类型"], parsed["弹窗"]
            );
            assert!(
                bridge
                    .view
                    .as_ref()
                    .unwrap()
                    .still_current(bridge.pid, true)
                    .unwrap()
            );
            if name == "Google Chrome" {
                assert_eq!(parsed["弹窗"], false);
                let response = bridge
                    .call("key_press", &json!({"key":"cmd+l"}), &cancel)
                    .unwrap();
                assert!(response.contains("窗口观察"));
                let state = bridge.call("ui_inspect", &json!({}), &cancel).unwrap();
                let data: serde_json::Value =
                    serde_json::from_str(state.split_once("窗口观察：").unwrap().1).unwrap();
                assert!(
                    matches!(
                        data["焦点类型"].as_str(),
                        Some("AXTextField" | "AXComboBox" | "AXSearchField")
                    ),
                    "unexpected role {}",
                    data["焦点类型"]
                );
                println!(
                    "Chrome: Cmd+L delivered to pinned process and address field focus verified"
                );
            }
        }
    });
    let start = Instant::now();
    while !worker.is_finished() && start.elapsed().as_secs() < 40 {
        let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.01f64];
        let _: () = msg_send![run,runUntilDate:until];
        a.tick();
    }
    assert!(worker.is_finished(), "UI integration check timed out");
    worker.join().unwrap();
}
