// [INPUT]: AgentBridge与窗口观察。
// [OUTPUT]: 保存观察基线并协调资源打开。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl AgentBridge {
    // Single store point for fresh observations: remembers whether this task
    // has ever held an action-ready view, so the guard's no-view branch can
    // distinguish the routine post-action invalidation from a planner that
    // has never seen the target window.
    pub(super) fn remember_view(&mut self, view: controls::observe::View) {
        if view.is_action_ready() {
            self.ever_action_ready = true;
        }
        self.view = Some(view);
    }

    pub(super) fn observe_focus_changes(&mut self) {
        if !controls::focus::is_chrome(self.pid) {
            self.focus_watch = None;
        } else if self.focus_watch.as_ref().is_none_or(|watch| watch.pid != self.pid) {
            self.focus_watch = controls::focus::Watch::start(self.pid);
        }
    }

    pub(super) fn observe_model_target(&mut self, scope: &Cancel) {
        self.has_model_turn = true;
        self.model_observation = None;
        if self.focus_watch.as_ref().is_some_and(|watch| watch.pid != self.pid) {
            self.focus_watch = None;
        }
        if !self.view.as_ref().is_some_and(|view| view.is_action_ready()) {
            return;
        }
        self.observe_focus_changes();
        let Some(view) = self.view.as_ref() else {
            return;
        };
        let Some(snapshot) = view.snapshot() else {
            return;
        };
        let timing = crate::diagnostics::performance::Span::new("desktop_observation");
        let Some(watch) = self.focus_watch.as_ref() else {
            if controls::focus::is_chrome(self.pid) {
                timing.record("unavailable", serde_json::json!({"snapshot_id":snapshot.id.get()}));
            }
            return;
        };
        let permit = watch.changes.permit(snapshot, view.sampled_at());
        if view.still_current(self.pid, true, scope).unwrap_or(false) {
            timing.record(
                "model_observed",
                serde_json::json!({
                    "task_id":self.task_id.get(),
                    "pid":self.pid,
                    "snapshot_id":snapshot.id.get(),
                    "age_ms":view.sampled_at().elapsed().as_millis(),
                    "frame_sequence":view.frame_sequence(),
                    "invalidated":permit.invalidated_by().is_some(),
                }),
            );
            self.model_observation = Some(permit);
        }
    }

    pub(super) fn reject_model_observation(
        &mut self,
        timing: &crate::diagnostics::performance::Span,
        action: Option<crate::desktop::coordinator::ActionId>,
    ) {
        let permit = self.model_observation.as_ref();
        let snapshot = permit.map(|permit| permit.snapshot);
        let change = permit.and_then(|permit| permit.invalidated_by());
        timing.record(
            "observation_rejected",
            serde_json::json!({
                "task_id":self.task_id.get(),
                "snapshot_id":snapshot.map(|snapshot| snapshot.id.get()),
                "action_id":action.map(|action| action.get()),
                "reason":change.map_or("snapshot_unavailable", |change| change.reason),
                "change_to_rejection_ms":change.map(|change| change.at.elapsed().as_millis()),
            }),
        );
        if self.view.as_ref().and_then(|view| view.snapshot()) == snapshot {
            self.view = None;
        }
        self.revision += 1;
    }

    pub(super) fn set_pending(&mut self, pending: bool) {
        self.pending = pending || self.cancel.is_unknown();
        self.progress.set_awaiting_verification(self.pending);
    }
    pub(super) fn reset_screen(&mut self) {
        if let Some(prefetch) = self.prefetch.as_mut() {
            prefetch.discard();
        }
        self.scroll_after = None;
        self.last_screen = None;
        self.stagnant_scroll = None;
    }
    pub(super) fn wait(&self, rx: mpsc::Receiver<Result<i32, String>>, action: &str) -> Result<i32, String> {
        let until = Instant::now() + std::time::Duration::from_secs(30);
        loop {
            self.cancel.check()?;
            if Instant::now() >= until {
                return Err(format!("{action}超时"));
            }
            match rx.recv_timeout(std::time::Duration::from_millis(20)) {
                Ok(result) => {
                    self.cancel.check()?;
                    return result;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err(format!("{action}已结束但未取得结果")),
            }
        }
    }
    pub(super) fn switch_app(
        &mut self,
        name: &str,
        launch: bool,
        baidu: Option<&str>,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<(), String> {
        self.cancel.check()?;
        cancel.check()?;
        self.reset_screen();
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Event::Switch(
                self.id,
                self.cancel.clone(),
                name.to_owned(),
                launch,
                baidu.map(str::to_owned),
                lease,
                reply,
            ))
            .map_err(|_| "已取消".to_string())?;
        self.pid = self.wait(rx, &format!("打开「{name}」"))?;
        Ok(())
    }
    pub(super) fn capture(&mut self) -> Result<(), String> {
        self.cancel.check()?;
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Event::AgentCapture(self.id, self.cancel.clone(), reply))
            .map_err(|_| "已取消".to_string())?;
        self.wait(rx, "启动屏幕感知").map(|_| ())
    }
    pub(super) fn resource(
        &mut self,
        resource: navigation::Resource,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<(), String> {
        self.cancel.check()?;
        cancel.check()?;
        self.reset_screen();
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Event::Resource(self.id, self.cancel.clone(), resource, lease, reply))
            .map_err(|_| "已取消".to_string())?;
        self.pid = self.wait(rx, "打开资源")?;
        Ok(())
    }
    // Multi-tab control for the default browser. Tab titles come from the
    // window's own radio-button tab strip; each open/switch/close is followed
    // by a fresh window-title check so the receipt names the page that is
    // actually in front, not merely that a shortcut was sent.
    pub(super) fn browser_tabs(
        &mut self,
        args: &serde_json::Value,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<String, String> {
        let action = args["action"].as_str().ok_or("browser_tabs 需要 action")?;
        let pid = self.pid;
        if pid <= 0 {
            return Err("尚未打开浏览器".into());
        }
        if !matches!(action, "list" | "open" | "switch" | "close") {
            return Err("browser_tabs 的 action 只能是 list、open、switch 或 close".into());
        }
        let read_tabs = |cancel: &Cancel| -> Result<(Vec<String>, String), String> {
            let view = controls::observe::read(pid, cancel, false)?;
            let parsed: serde_json::Value =
                serde_json::from_str(&view.summary).map_err(|_| "无法解析浏览器窗口观察".to_owned())?;
            let titles = parsed["控件"]
                .as_array()
                .map(|controls| {
                    controls
                        .iter()
                        .filter(|control| control["类型"].as_str() == Some("单选"))
                        .filter_map(|control| control["名称"].as_str())
                        .map(str::trim)
                        .filter(|name| !name.is_empty() && *name != "全选")
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let title = controls::observe::focused_window(pid)
                .map(|state| state.title)
                .unwrap_or_default();
            Ok((titles, title))
        };
        let wait_title = |cancel: &Cancel, check: &dyn Fn(&str) -> bool, what: &str| -> Result<String, String> {
            let start = Instant::now();
            loop {
                cancel.check()?;
                let title = controls::observe::focused_window(pid)
                    .map(|state| state.title)
                    .unwrap_or_default();
                if check(&title) {
                    return Ok(title);
                }
                if start.elapsed() > std::time::Duration::from_millis(2500) {
                    return Err(format!(
                        "{what}：标签操作已提交，但未核实到窗口标题变化（当前：{title}）"
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(70));
            }
        };
        let press = |bridge: &mut Self, key: &str| -> Result<(), String> {
            if !unsafe { controls::ax_ready() } {
                return Err("[BLOCKED_PERMISSION_AX] 标签页操作需要辅助功能权限".into());
            }
            let screen = bridge.screen;
            let tx = bridge.tx.clone();
            let id = bridge.id;
            let cancel_owned = bridge.cancel.clone();
            let mut notify = |notice| {
                let _ = tx.send(Event::ScopedNotice(id, cancel_owned.clone(), notice));
            };
            controls::pilot::key_step(pid, screen, key, cancel, lease, &mut notify).map(|_| ())
        };
        let (tabs, title) = read_tabs(cancel)?;
        match action {
            "list" => {
                let mut out = format!("当前标签页：{title}\n标签列表（{} 项）：", tabs.len());
                for (index, tab) in tabs.iter().enumerate() {
                    out.push_str(&format!("\n{}. {tab}", index + 1));
                }
                Ok(out)
            }
            "open" => {
                let before = title.clone();
                let before_count = tabs.len();
                press(self, "cmd+t")?;
                let after = wait_title(cancel, &|now| !now.is_empty() && now != before, "新建标签页")?;
                let (after_tabs, _) = read_tabs(cancel).unwrap_or_default();
                if after_tabs.len() < before_count.saturating_add(1) && after == before {
                    return Err("新建标签页未核实到新标签".into());
                }
                Ok(format!(
                    "已新建标签页并核对当前窗口：{after}（标签 {} → {}）",
                    before_count,
                    after_tabs.len().max(before_count + 1)
                ))
            }
            "switch" => {
                let wanted = args["title"]
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or("切换标签页需要 title 关键字")?;
                let pick = |tabs: &[String]| -> Result<String, String> {
                    let exact: Vec<&String> = tabs.iter().filter(|tab| tab.as_str() == wanted).collect();
                    let contains: Vec<&String> = tabs.iter().filter(|tab| tab.contains(wanted)).collect();
                    let hits = if exact.len() == 1 { exact } else { contains };
                    match hits.as_slice() {
                        [] => Err(format!(
                            "没有标题包含「{wanted}」的标签页；当前有 {} 个标签页",
                            tabs.len()
                        )),
                        [tab] => Ok((*tab).clone()),
                        _ => Err(format!(
                            "有 {} 个标签页的标题都匹配「{wanted}」，请给出更精确的标题",
                            hits.len()
                        )),
                    }
                };
                let target = pick(&tabs)?;
                if title.contains(target.as_str()) {
                    return Ok(format!("当前已在标签页「{target}」"));
                }
                let mut reached = false;
                for _ in 0..tabs.len() + 2 {
                    press(self, "cmd+shift+]")?;
                    std::thread::sleep(std::time::Duration::from_millis(90));
                    let now = controls::observe::focused_window(pid)
                        .map(|state| state.title)
                        .unwrap_or_default();
                    if now.contains(target.as_str()) {
                        reached = true;
                        break;
                    }
                }
                let after = controls::observe::focused_window(pid)
                    .map(|state| state.title)
                    .unwrap_or_default();
                if !reached && !after.contains(target.as_str()) {
                    return Err(format!("切换标签页后未核实到「{target}」（当前：{after}）"));
                }
                Ok(format!("已切换到标签页「{target}」：{after}"))
            }
            "close" => {
                let wanted = args["title"].as_str().map(str::trim).filter(|value| !value.is_empty());
                let mut target = title.clone();
                if let Some(wanted) = wanted {
                    let exact: Vec<&String> = tabs.iter().filter(|tab| tab.as_str() == wanted).collect();
                    let contains: Vec<&String> = tabs.iter().filter(|tab| tab.contains(wanted)).collect();
                    let Some(found) = (if exact.len() == 1 { exact } else { contains })
                        .first()
                        .copied()
                        .cloned()
                    else {
                        return Err(format!("没有标题包含「{wanted}」的标签页"));
                    };
                    if !title.contains(found.as_str()) {
                        let mut reached = false;
                        for _ in 0..tabs.len() + 2 {
                            press(self, "cmd+shift+]")?;
                            std::thread::sleep(std::time::Duration::from_millis(90));
                            let now = controls::observe::focused_window(pid)
                                .map(|state| state.title)
                                .unwrap_or_default();
                            if now.contains(found.as_str()) {
                                reached = true;
                                break;
                            }
                        }
                        if !reached {
                            return Err(format!("未能切换到标签页「{found}」后关闭"));
                        }
                    }
                    target = found;
                }
                press(self, "cmd+w")?;
                let after = wait_title(cancel, &|now| !now.is_empty() && now != target, "关闭标签页")?;
                Ok(format!("已关闭标签页「{target}」，当前窗口：{after}"))
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn browser_search_receipt(
        &mut self,
        browser: &str,
        query: &str,
        cancel: &Cancel,
    ) -> Result<String, String> {
        let opened = format!("已向{browser}提交百度搜索「{query}」并核实浏览器在前台");
        // A freshly opened browser page can be readable a fraction of a second
        // after the window is activated. Retry the whole capture + read once,
        // while preserving cancellation, intent changes and capability blocks.
        // The retry consumes the same read budget as every other observation.
        let attempts = 2u32.min(8u32.saturating_sub(self.screen_reads));
        let mut started = 0u32;
        let read: Result<Option<String>, String> = read_with_retry(
            attempts,
            || {
                started += 1;
                self.capture()?;
                self.read_visible(true, cancel)
            },
            |error| browser_search_abort(error),
            || wait_briefly(cancel, std::time::Duration::from_millis(180)),
        );
        self.screen_reads = self.screen_reads.saturating_add(started);
        let read = read?;
        Ok(combine_browser_search_receipt(read, opened))
    }
    // Run verified accessibility steps against the current target app.
    pub(super) fn run_steps(
        &mut self,
        steps: Vec<crate::task::Step>,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<String, String> {
        let plan = crate::task::Plan::from_steps(steps)?;
        self.execute_plan(plan, cancel, lease)
    }
    pub(super) fn run_edit_steps(
        &mut self,
        steps: Vec<crate::task::Step>,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<String, String> {
        let plan = crate::task::Plan::from_agent_steps(steps)?;
        self.execute_plan(plan, cancel, lease)
    }
    fn execute_plan(
        &mut self,
        plan: crate::task::Plan,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<String, String> {
        if plan.requires_action_slot() {
            cancel.begin_shared_plan()?;
            if !lease.is_owned() {
                return Err("写计划缺少外层动作票据".into());
            }
        } else {
            cancel.begin_shared_readonly_plan()?;
        }
        let screen = self.screen;
        let tx = self.tx.clone();
        let id = self.id;
        let mut final_verified = false;
        let mut notify = |notice| {
            final_verified = matches!(notice, Notice::Verified(_));
            let _ = tx.send(Event::ScopedNotice(id, cancel.clone(), notice));
        };
        let mut ax = controls::Ax::new(self.pid, self.tx.clone(), id, screen);
        let result = self.protect_result(objc2::rc::autoreleasepool(|_| {
            crate::task::run(&mut ax, plan, cancel, &mut notify)
        }));
        self.last_plan_verified = result.is_ok() && final_verified;
        result
    }
    pub(super) fn step(&self, op: crate::task::Op, label: &str, text: Option<&str>) -> crate::task::Step {
        crate::task::Step {
            op,
            label: label.to_owned(),
            text: text.map(str::to_owned),
        }
    }
}
