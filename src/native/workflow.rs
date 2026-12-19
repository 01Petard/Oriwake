// Main-thread presenter for the desktop runner. The AX worker only sees immutable steps.
use super::*;
use crate::task::{self, Bounds, Cancel, Notice, Op, Plan};
pub struct Job {
    pub pid: i32,
    cancel: Cancel,
    plan: Option<Plan>,
    confirm: Option<(Sender<()>, Instant)>,
    fallback: Option<String>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.stop()
    }
}
impl App {
    pub(super) unsafe fn cancel_request(&mut self) {
        self.suspended = None;
        self.switching = None;
        self.motion = None;
        if let Some(h) = self.http.take() {
            h.abort()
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
        }
        self.clear_target();
        let _: () = msg_send![self.speaker, stopSpeaking];
    }
    pub(super) unsafe fn clear_confirm(&self) {
        let _: () = msg_send![self.confirm,setEnabled:Bool::NO];
        let _: () = msg_send![self.confirm,setTitle:&*ns("确认操作")];
    }
    pub(super) unsafe fn confirm_step(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        let Some((tx, deadline)) = job.confirm.take() else {
            return;
        };
        let front = active();
        if Instant::now() >= deadline
            || (!self.demo.active && front != std::process::id() as i32 && front != job.pid)
        {
            self.cancel_request();
            return set(self.status, "目标应用变化或确认过期，任务已取消");
        }
        self.clear_target();
        if tx.send(()).is_ok() {
            set(self.status, "正在重新核对控件…")
        } else {
            set(self.status, "操作已失效")
        }
    }
    pub(super) unsafe fn desktop(&mut self, goal: &str, allow_model: bool) {
        self.dispatch_plan(Plan::local(goal), allow_model.then_some(goal))
    }
    pub(super) unsafe fn literal(&mut self, op: Op, label: String) {
        self.dispatch_plan(Plan::literal(op, label), None)
    }
    unsafe fn dispatch_plan(&mut self, parsed: Result<Plan, String>, model_goal: Option<&str>) {
        let pid = self.pid;
        self.last_label = None;
        if !self.demo.active
            && !parsed.as_ref().is_ok_and(Plan::starts_with_switch)
            && (pid <= 0 || pid == std::process::id() as i32)
        {
            return set(self.status, "请先切换到目标应用，再唤起面板");
        }
        let id = self.session.revision;
        let fallback = if self.demo.active {
            None
        } else {
            parsed.as_ref().ok().and_then(Plan::guide_label)
        };
        self.job = Some(Job {
            pid,
            cancel: Cancel::default(),
            plan: None,
            confirm: None,
            fallback,
        });
        match (parsed, model_goal) {
            (Ok(plan), _) => self.start_plan(plan),
            (Err(_), Some(goal)) => {
                let p = self.profile.clone();
                let goal = goal.to_string();
                let tx = self.tx.clone();
                set(self.status, "正在规划 · 只发送本次指令");
                self.http = Some(crate::model::spawn(async move {
                    let _ = tx.send(Event::Plan(id, p.plan(goal).await));
                }));
            }
            (Err(e), None) => {
                self.job = None;
                set(self.status, &e)
            }
        }
    }
    pub(super) unsafe fn start_plan(&mut self, plan: Plan) {
        let Some(job) = self.job.as_mut() else { return };
        if self.demo.active && plan.requires_desktop() {
            return self.complete(Err("请退出练习后再切换应用或标注".into()));
        }
        if plan.needs_video() && self.video.is_none() {
            return self.complete(Err("请先开启屏幕感知，再执行包含标注的任务".into()));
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
        self.add(&format!("计划 · {source}"), &plan.summary());
        std::thread::spawn(move || {
            let send = |notice| {
                let _ = tx.send(Event::Notice(id, notice));
            };
            let result = if demo {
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
                self.mark_bounds(b);
                let app = if self.demo.active {
                    "练习".into()
                } else {
                    navigation::running_name(self.pid).unwrap_or_else(|| "目标应用".into())
                };
                self.add(&format!("待确认 · {app}"), &s);
                self.job.as_mut().unwrap().confirm = Some((tx, until));
                let _: () = msg_send![self.confirm,setEnabled:Bool::YES];
                set(self.status, &format!("{s} · 核对后确认"));
            }
            Notice::Verified(s) => self.add("进度", &s),
        }
    }
    pub(super) unsafe fn complete(&mut self, result: Result<String, String>) {
        self.clear_confirm();
        let Some(mut job) = self.job.take() else {
            return;
        };
        let fallback = job.fallback.take();
        match result {
            Ok(s) => {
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
                self.add("已停止", &e);
                set(self.status, &e)
            }
        }
    }
    pub(super) unsafe fn takeover(&mut self, movement: bool) {
        let Some(job) = self.job.as_ref() else { return };
        // Allow the pointer to travel to the manual confirmation button.
        if movement && job.confirm.is_some() {
            return;
        }
        let pid = job.pid;
        let rest = match &job.plan {
            Some(plan) => job.cancel.interrupt(plan),
            None => {
                job.cancel.stop();
                Err("已中断规划，请重新提交".into())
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
            confirm: None,
            fallback: None,
        });
        self.start_plan(plan);
    }
    pub(super) unsafe fn moving(&mut self, dx: f64, dy: f64) {
        if self.job.is_none() && self.switching.is_none() {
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
            self.takeover(true)
        }
    }
    pub(super) unsafe fn update_confirm(&self) {
        let _: () = msg_send![self.yield_button,setEnabled:Bool::new(self.job.is_some()||self.suspended.is_some())];
        let _: () = msg_send![self.yield_button,setTitle:&*ns(if self.suspended.is_some(){"继续"}else{"暂停"})];
        if let Some((_, until)) = self.job.as_ref().and_then(|j| j.confirm.as_ref()) {
            let left = until
                .saturating_duration_since(Instant::now())
                .as_millis()
                .div_ceil(1000);
            let _: () = msg_send![self.confirm,setTitle:&*ns(&format!("确认 · {left}s"))];
        }
    }
}
