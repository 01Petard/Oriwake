// Main-thread presenter for the desktop runner. The AX worker only sees immutable steps.
use super::*;
use crate::task::{self, Bounds, Cancel, Notice, Op, Plan};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn controls_desktop(tool: &str) -> bool {
    !matches!(tool, "web_search" | "read_page" | "find_apps")
}

pub struct Job {
    pub pid: i32,
    cancel: Cancel,
    plan: Option<Plan>,
    pub goal: Option<String>,
    fallback: Option<String>,
    planner_goal: Option<String>,
    pub agent: bool,
    desktop_active: Arc<AtomicBool>,
}
impl Job {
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
            !matches!(tool, "web_search" | "read_page" | "find_apps")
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
        self.job = None;
        self.ducked = None;
        self.resume_voice = None;
        self.playback = crate::dialogue::Playback::default();
        self.restart_after_read = false;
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
        let _: () = msg_send![self.speaker, stopSpeaking];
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

        if self.compact {
            self.toggle_compact()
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
        match Plan::local(goal) {
            // An application name the local matcher cannot resolve, or a
            // sentence the local grammar cannot express, goes to the agent
            // loop: the model plans, calls tools, and observes each result.
            Ok(plan) if allow_model && !self.demo.active => {
                if let Some(name) = plan.single_open()
                    && navigation::installed(name).is_err()
                {
                    return self.start_agent(goal);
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
        let Some(job) = self.job.as_mut() else { return };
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
        std::thread::spawn(move || {
            let usage = std::sync::Arc::new(std::sync::Mutex::new(crate::model::Usage::default()));
            let bridge_profile = profile.clone();
            let mut brain = ProfileBrain {
                profile,
                usage: usage.clone(),
            };
            let mut bridge = AgentBridge {
                desktop_active,
                tx: tx.clone(),
                id,
                cancel: cancel.clone(),
                pid: startup_pid,
                screen,
                profile: bridge_profile,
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
                &mut || None,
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
        if self.compact {
            self.toggle_compact()
        }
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
                self.clear_target();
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
                    self.show_answer(&s);
                }
                if job.plan.as_ref().is_some_and(Plan::pilot) {
                    self.show_answer(&s);
                }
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
                set(self.status, &s)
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
    pub(super) unsafe fn passive_input(&mut self, reason: &str) {
        if !self.job.as_ref().is_some_and(Job::passive_takeover) {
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
                set(self.status, "已让出控制 · 点继续后将重新定位");
            }
            Ok(None) => set(self.status, "已让出控制 · 没有剩余步骤"),
            Err(e) => set(self.status, &e),
        }
        self.update_confirm();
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
            desktop_active: Arc::default(),
        });
        self.start_plan(plan);
    }
    pub(super) unsafe fn moving(&mut self, dx: f64, dy: f64) {
        if !self.job.as_ref().is_some_and(Job::passive_takeover) {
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
    pub(super) unsafe fn update_confirm(&self) {
        let _: () = msg_send![self.yield_button,setEnabled:Bool::new(self.job.is_some()||self.suspended.is_some())];
        let _: () = msg_send![self.yield_button,setTitle:&*ns(if self.suspended.is_some(){"继续"}else{"暂停"})];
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
}

// Bridges agent tool calls to the main thread. Launches and file opens reuse
// the same verified Resource/Switch requests as the deterministic runner.
struct AgentBridge {
    desktop_active: Arc<AtomicBool>,
    tx: UiSender,
    id: u64,
    cancel: Cancel,
    pid: i32,
    screen: NSSize,
    profile: Profile,
}

fn installed_names(keyword: &str) -> Vec<String> {
    let needle = crate::navigation::app_key(keyword);
    // Spoken Chinese names often differ from the bundle's English file name.
    let aliases: &[&str] = match needle.as_str() {
        "微信" | "wechat" | "weixin" | "personalwechat" => {
            &["微信", "wechat", "weixin", "xinwechat"]
        }
        "企业微信" | "wecom" | "workwechat" | "wecomwork" => {
            &["企业微信", "wecom", "workwechat"]
        }
        "excel" | "微软件excel" | "微软excel" => &["excel", "microsoft excel"],
        "word" | "微软word" => &["word", "microsoft word"],
        "qq" => &["qq", "tencent qq"],
        _ => &[],
    };
    let wants_work = needle.contains("企业") || needle.contains("wecom") || needle.contains("work");
    let mut roots = vec![
        std::path::PathBuf::from("/Applications"),
        std::path::PathBuf::from("/System/Applications"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(std::path::PathBuf::from(home).join("Applications"));
    }
    let mut names = Vec::new();
    for root in roots {
        for dir in [root.join("Utilities"), root] {
            let Ok(items) = std::fs::read_dir(&dir) else {
                continue;
            };
            for item in items.flatten() {
                let path = item.path();
                if path.extension().is_none_or(|e| e != "app") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let info = path.join("Contents/Info.plist");
                let read = |key: &str| -> String {
                    let bytes = std::fs::read(&info).unwrap_or_default();
                    let text = String::from_utf8_lossy(&bytes);
                    let marker = format!("<key>{key}</key>");
                    text.split_once(&marker)
                        .and_then(|(_, rest)| rest.split_once("<string>"))
                        .and_then(|(_, rest)| rest.split_once("</string>"))
                        .map(|(value, _)| crate::navigation::app_key(value))
                        .unwrap_or_default()
                };
                let display = read("CFBundleDisplayName");
                let id = read("CFBundleIdentifier");
                let key = crate::navigation::app_key(stem);
                let fields = [key.as_str(), display.as_str(), id.as_str()];
                let work_app = fields
                    .iter()
                    .any(|f| f.contains("企业微信") || f.contains("wecom"));
                // Asking for 微信 must not return 企业微信 and vice versa.
                if work_app != wants_work && (needle == "微信" || wants_work) {
                    continue;
                }
                let hit = if needle.is_empty() {
                    true
                } else {
                    fields.iter().any(|f| f.contains(&needle))
                        || aliases.iter().any(|a| {
                            let a = crate::navigation::app_key(a);
                            fields.iter().any(|f| f.contains(&a))
                        })
                };
                if hit {
                    names.push(stem.to_owned());
                }
            }
        }
    }
    names.sort();
    names.dedup();
    names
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
            "web_search" => {
                let query = text("query").ok_or("缺少搜索关键词")?;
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
            "type_text" => {
                let value = args["text"].as_str().ok_or("缺少 text 文本")?;
                if value.is_empty() || value.chars().count() > 500 {
                    return Err("文本需为 1 至 500 个字符".into());
                }
                if value.chars().any(|c| c.is_control() && c != '\n') {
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
                let front = unsafe { active() };
                let pid = if front == std::process::id() as i32 {
                    self.pid
                } else {
                    front
                };
                if pid <= 0 || pid == std::process::id() as i32 {
                    return Err("没有找到正在前台的目标应用，请先用 open_app 打开它".into());
                }
                self.pid = pid;
                let screen = self.screen;
                let profile = self.profile.clone();
                let tx = self.tx.clone();
                let id = self.id;
                let mut notify = |notice| {
                    let _ = tx.send(Event::Notice(id, notice));
                };
                controls::pilot::run(pid, screen, profile, &goal, image, cancel, &mut notify)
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
                }
                .validate()?;
                let home = std::env::var_os("HOME").ok_or("找不到用户主目录")?;
                let desktop = std::path::Path::new(&home).join("Desktop");
                if !desktop.is_dir() {
                    return Err("找不到桌面目录".into());
                }
                cancel.check()?;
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
                let names = installed_names(&keyword);
                if names.is_empty() {
                    Ok(format!("本机未找到名称包含「{keyword}」的应用"))
                } else {
                    let shown: Vec<&str> = names.iter().take(20).map(String::as_str).collect();
                    Ok(format!("本机已安装的匹配应用：{}", shown.join("、")))
                }
            }
            other => Err(format!("未知工具 {other}")),
        }
    }
}
