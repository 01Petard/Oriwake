// [INPUT]: Ax和Desktop协议。
// [OUTPUT]: 执行控件动作并等待可验证状态。
// [POS]: 由 native/controls.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl Desktop for Ax {
    type Target = Target;
    fn wait_probe(&mut self, step: &Step, cancel: &Cancel) -> Result<WaitProbe<Self::Target>, String> {
        let front = unsafe { active() };
        if front != self.pid && front != std::process::id() as i32 {
            self.clear_wait_cache();
            return Err("目标应用已离开前台".into());
        }

        let probe_timing = crate::diagnostics::performance::Span::new("ui_wait_probe");
        let refresh_due = self
            .wait_refreshed_at
            .is_none_or(|refreshed| refreshed.elapsed() >= WAIT_BASELINE_TTL);
        let baseline = if refresh_due {
            self.clear_wait_cache();
            // Record after the bounded scan returns. Recording before it made
            // every ~900 ms scan look immediately stale and caused repeated
            // full traversals during a single ui_wait call.
            let view = observe::read(self.pid, cancel, true);
            self.wait_refreshed_at = Some(Instant::now());
            let view = match view {
                Ok(view) => view,
                Err(error) if provisional_wait_error(&error) => {
                    // An incomplete scan is still the result of this refresh
                    // window. Keep it provisional until the TTL expires rather
                    // than falling into baseline=None on the next poll and
                    // surfacing an immediate failure.
                    if observation_incomplete(&error) {
                        self.wait_incomplete = true;
                    }
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"provisional",
                            "phase_error":true,
                            "rechecked":false,
                            "structure_matches":false
                        }),
                    );
                    return Ok(WaitProbe::AbsentProvisional);
                }
                Err(error) => {
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"error",
                            "phase_error":true,
                            "rechecked":false,
                            "structure_matches":false
                        }),
                    );
                    return Err(error);
                }
            };
            if view.sparse || view.partial || !view.is_action_ready() {
                probe_timing.record(
                    "end",
                    serde_json::json!({
                        "result":"incomplete",
                        "sparse":view.sparse,
                        "partial":view.partial,
                        "ready":view.is_action_ready(),
                        "nodes":view.nodes,
                        "controls":view.controls_count,
                        "semantic_nodes":view.semantic_count,
                        "rechecked":false,
                        "structure_matches":false
                    }),
                );
                // A settled-but-semantically-empty or partial structure is
                // not evidence that a requested control is absent. Stop the
                // wait with the explicit observation boundary instead of
                // returning AbsentSettled. Keep the poll provisional and
                // re-scan after the bounded TTL so a lazy AX tree can recover.
                self.wait_incomplete = true;
                self.wait_refreshed_at = Some(Instant::now());
                return Ok(WaitProbe::AbsentProvisional);
            }
            self.wait_incomplete = false;
            self.wait_baseline = Some(view.clone_for_retry());
            view
        } else {
            // A previous refresh was incomplete. Keep that provisional result
            // until the bounded refresh interval expires instead of stacking
            // another full settling scan into the wait loop.
            if self.wait_incomplete {
                return Ok(WaitProbe::AbsentProvisional);
            }
            self.wait_baseline
                .as_ref()
                .map(observe::View::clone_for_retry)
                .ok_or_else(|| OBSERVATION_INCOMPLETE.to_owned())?
        };

        let mut budget = ScanBudget::for_wait();
        let mut expected_window = None;
        let lookup = unsafe { self.lookup_once(step, cancel, &mut budget, &mut expected_window) };
        match lookup {
            Ok(Some(hit)) => {
                let front = unsafe { active() };
                if front != self.pid && front != std::process::id() as i32 {
                    self.clear_wait_cache();
                    return Err("目标应用已离开前台".into());
                }
                let current_window = objc2::rc::autoreleasepool(|_| unsafe {
                    let (_, window) = pilot::target(self.pid)?;
                    Ok::<_, String>(window)
                })?;
                let target_in_current_window = unsafe { CFEqual(hit.0.window.0, current_window.0) };
                if !target_in_current_window || !baseline.window_matches(&current_window) {
                    self.clear_wait_cache();
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"provisional",
                            "window_changed":true,
                            "nodes":baseline.nodes,
                            "controls":baseline.controls_count,
                            "semantic_nodes":baseline.semantic_count,
                            "rechecked":false,
                            "structure_matches":false
                        }),
                    );
                    return Ok(WaitProbe::AbsentProvisional);
                }
                // A bound lookup can race a window/focus rebuild. Do not hand
                // out coordinates unless the complete action-ready structure
                // still matches the baseline that justified the wait.
                let structure_matches = match baseline.structure_matches(self.pid, baseline.fingerprint(), true, cancel)
                {
                    Ok(matches) => matches,
                    Err(error) if provisional_wait_error(&error) => false,
                    Err(error) => {
                        self.clear_wait_cache();
                        return Err(error);
                    }
                };
                if !structure_matches {
                    self.clear_wait_cache();
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"provisional",
                            "structure_changed":true,
                            "nodes":baseline.nodes,
                            "controls":baseline.controls_count,
                            "semantic_nodes":baseline.semantic_count,
                            "rechecked":true,
                            "structure_matches":false
                        }),
                    );
                    return Ok(WaitProbe::AbsentProvisional);
                }
                probe_timing.record(
                    "end",
                    serde_json::json!({
                        "result":"found",
                        "sparse":false,
                        "partial":false,
                        "ready":true,
                        "nodes":baseline.nodes,
                        "controls":baseline.controls_count,
                        "semantic_nodes":baseline.semantic_count,
                        "rechecked":true,
                        "structure_matches":structure_matches
                    }),
                );
                self.clear_wait_cache();
                Ok(WaitProbe::Found(hit.0, hit.1))
            }
            Err(error) if provisional_wait_error(&error) => {
                self.clear_wait_cache();
                probe_timing.record(
                    "end",
                    serde_json::json!({
                        "result":"provisional",
                        "phase_error":true,
                        "rechecked":false,
                        "structure_matches":false
                    }),
                );
                Ok(WaitProbe::AbsentProvisional)
            }
            Err(error) => {
                self.clear_wait_cache();
                probe_timing.record(
                    "end",
                    serde_json::json!({
                        "result":"error",
                        "phase_error":true,
                        "rechecked":false,
                        "structure_matches":false
                    }),
                );
                Err(error)
            }
            Ok(None) => {
                if self.wait_rechecked {
                    self.clear_wait_cache();
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"absent_provisional",
                            "rechecked":true,
                            "structure_matches":false
                        }),
                    );
                    return Ok(WaitProbe::AbsentProvisional);
                }
                self.wait_rechecked = true;
                let unchanged = match baseline.still_matches(self.pid, true, cancel) {
                    Ok(unchanged) => unchanged,
                    Err(error) if provisional_wait_error(&error) => false,
                    Err(error) => {
                        self.clear_wait_cache();
                        return Err(error);
                    }
                };
                if unchanged {
                    // The target was absent both in the bounded lookup and in
                    // a fresh complete structure check matching an action-ready
                    // baseline at the same window and focus.
                    self.clear_wait_cache();
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"absent_settled",
                            "sparse":false,
                            "partial":false,
                            "ready":true,
                            "nodes":baseline.nodes,
                            "controls":baseline.controls_count,
                            "semantic_nodes":baseline.semantic_count,
                            "rechecked":true,
                            "structure_matches":true
                        }),
                    );
                    Ok(WaitProbe::AbsentSettled)
                } else {
                    self.clear_wait_cache();
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"absent_provisional",
                            "nodes":baseline.nodes,
                            "controls":baseline.controls_count,
                            "semantic_nodes":baseline.semantic_count,
                            "rechecked":true,
                            "structure_matches":false
                        }),
                    );
                    Ok(WaitProbe::AbsentProvisional)
                }
            }
        }
    }
    fn scroll(
        &mut self,
        lines: i32,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<(), String> {
        self.clear_wait_cache();
        // 本地直达滚动是用户明说的无破坏动作，pilot 层的确认自动批准；
        // 否则 15 秒无人应答失败后会升级到慢速看屏路径。
        let mut notify = |notice: Notice| {
            if let Notice::Confirm(_, _, tx, _) = notice {
                let _ = tx.send(());
            }
        };
        pilot::scroll_step(self.pid, self.screen, lines, cancel, lease, None, &mut notify).map(|_| ())
    }
    fn switch(
        &mut self,
        name: &str,
        launch: bool,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<(), String> {
        self.activate(name, launch, None, cancel, lease)
    }
    fn baidu(
        &mut self,
        browser: &str,
        query: &str,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<(), String> {
        self.activate(browser, true, Some(query.into()), cancel, lease)
    }
    fn resource(
        &mut self,
        step: &Step,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<String, String> {
        self.clear_wait_cache();
        use navigation::Resource;
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or("找不到个人目录")?;
        let (resource, summary, created) = match step.op {
            Op::Document => {
                let draft = crate::documents::document::Draft {
                    title: step.label.clone(),
                    content: step.text.clone().ok_or("缺少正文")?,
                    ext: String::new(),
                }
                .validate()?;
                let root = if launch_args().get(1).map(String::as_str) == Some("--check-document") {
                    std::env::temp_dir().join(format!("wali-doc-check-{}", std::process::id()))
                } else {
                    home.join("Desktop")
                };
                cancel.check()?;
                cancel.mark_dispatched(lease)?;
                let file = draft.create(&root)?;
                let name = file.file_name().unwrap().to_string_lossy().into_owned();
                (
                    Resource::Document(file),
                    format!("已写入并核对「{name}」 · {} 字", draft.content.chars().count()),
                    true,
                )
            }
            Op::Folder => {
                let path = home.join(crate::desktop::navigation::folder(&step.label).ok_or("未识别目录")?);
                if !path.is_dir() {
                    return Err("没有找到这个文件夹".into());
                }
                (
                    Resource::Folder(path),
                    format!("已向访达提交打开「{}」的请求", step.label),
                    false,
                )
            }
            Op::Web => (
                Resource::Web(
                    step.text.clone().ok_or("缺少网址")?,
                    crate::desktop::navigation::DEFAULT_BROWSER,
                ),
                format!("浏览器已接收「{}」的访问请求", step.label),
                false,
            ),
            _ => return Err("不支持的资源类型".into()),
        };
        let (tx, rx) = mpsc::channel();
        cancel.check()?;
        self.tx
            .send(Event::Resource(self.id, cancel.clone(), resource, lease, tx))
            .map_err(|_| "界面已退出")?;
        let result = rx.recv().map_err(|_| "已取消打开")?;
        self.pid = result.map_err(|e| {
            if created {
                format!("{summary}，但打开失败。{e}")
            } else {
                e
            }
        })?;
        self.clear_wait_cache();
        cancel.check()?;
        Ok(if created {
            format!("{summary} · 文本编辑已激活")
        } else {
            summary
        })
    }
    fn mark(&mut self, label: &str, cancel: &Cancel) -> Result<Bounds, String> {
        self.clear_wait_cache();
        let start = Instant::now();
        let mut after = self.after.unwrap_or_default();
        while start.elapsed() < Duration::from_secs(3) {
            cancel.check()?;
            if let Some(b) = video::resolve_latest(label, &mut after)? {
                cancel.check()?;
                return Ok(Bounds(
                    b.origin.x * self.screen.width,
                    (1. - b.origin.y - b.size.height) * self.screen.height,
                    b.size.width * self.screen.width,
                    b.size.height * self.screen.height,
                ));
            }
            std::thread::sleep(Duration::from_millis(16))
        }
        Err(format!("未能唯一定位「{label}」，后续步骤已停止"))
    }
    fn find(&mut self, step: &Step, cancel: &Cancel) -> Result<Option<(Target, Bounds)>, String> {
        objc2::rc::autoreleasepool(|_| unsafe { self.lookup(step, cancel) })
    }
    fn checked(&self, target: &Target) -> Option<bool> {
        target.value
    }
    fn press(
        &mut self,
        step: &Step,
        target: Target,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<(), String> {
        self.clear_wait_cache();
        let (now, _) = self.find(step, cancel)?.ok_or("原目标已消失")?;
        unsafe {
            if !CFEqual(target.node.0, now.node.0)
                || !CFEqual(target.window.0, now.window.0)
                || target.frame != now.frame
                || target.value != now.value
            {
                return Err("目标已变化，取消点击".into());
            }
            if boolean(now.node.0, "AXEnabled") != Some(true) {
                return Err("控件不可用".into());
            }
            let front = active();
            if front != self.pid && front != std::process::id() as i32 {
                return Err("目标应用已离开前台，取消点击".into());
            }
            cancel.check()?;
            self.after = Some(video::current_frame());
            let mut node = now.node.0;
            // Chromium web content ignores AXPress (reports success, fires no
            // event) and silently drops AXValue writes on checkboxes — a real
            // CG click is the only reliable actuator inside an AXWebArea.
            let web = under_web_area(node);
            let role = string(node, "AXRole");
            let at = |f: NSRect| NSPoint::new(f.origin.x + f.size.width / 2., f.origin.y + f.size.height / 2.);
            if web && matches!(role.as_str(), "AXButton" | "AXLink" | "AXRadioButton") {
                return pilot::cg_click(self.pid, at(now.frame), cancel, lease);
            }
            // Chromium web checkboxes keep AXValue unreadable but writable —
            // set the wanted state directly. A blind AXPress toggle could
            // undo the user's desired state when the current one is unknown.
            if let Some(wanted) = now.set {
                let key = ns("AXValue");
                cancel.check()?;
                cancel.mark_dispatched(lease)?;
                if AXUIElementSetAttributeValue(
                    node,
                    Retained::as_ptr(&key) as Obj,
                    if wanted { kCFBooleanTrue } else { kCFBooleanFalse },
                ) != 0
                {
                    return Err("复选框状态无法通过辅助功能设置".into());
                }
                match boolean(node, "AXValue") {
                    Some(actual) if actual != wanted => {
                        return Err("复选框设置未生效，已停止".into());
                    }
                    Some(_) => return Ok(()),
                    // The write was accepted but the state stays unreadable
                    // (Chromium drops checkbox writes) — one real click at
                    // the box applies it; the set was a no-op so the toggle
                    // cannot undo a committed value.
                    None if web => {
                        return Err("应用已接受复选框设置但无法读回，请核对状态，避免重复点击".into());
                    }
                    None => {
                        return Err("应用已接受复选框设置但无法读回，请核对状态，避免重复点击".into());
                    }
                }
            }
            // Never toggle a checkbox that is neither readable nor writable.
            if now.value.is_none() && step.wanted().is_some() {
                return Err("复选框状态未知且不可设置，已停止".into());
            }
            // Catalyst toolbar pop-ups (计算器的「模式」): AXPress on the
            // wrapping AXButton reports success but never opens the menu.
            // The real opener is an inner AXMenuButton — press that instead.
            // Catalyst menu items (弹出菜单里的「科学」等) return success from
            // AXPress but never activate. Post a real CG click at the item
            // center instead — AX frames are bottom-left, CG events top-left.
            if string(now.node.0, "AXRole") == "AXMenuItem" {
                let f = now.frame;
                // AX frames are already top-left origin (same space as CG
                // events — the dump places menu items below the toolbar), so
                // the item center posts as-is.
                let at = NSPoint::new(f.origin.x + f.size.width / 2., f.origin.y + f.size.height / 2.);
                return pilot::cg_click(self.pid, at, cancel, lease);
            }
            // Keep the replacement element alive for the whole press below.
            let inner = if string(node, "AXRole") != "AXMenuButton" {
                menu_button_descendant(node)
            } else {
                None
            };
            if let Some(i) = &inner {
                node = i.0;
            }
            cancel.check()?;
            cancel.mark_dispatched(lease)?;
            if AXUIElementPerformAction(node, Retained::as_ptr(&ns("AXPress")) as Obj) == 0 {
                cancel.check()?;
                Ok(())
            } else {
                Err("未收到执行成功回执，不会自动重试".into())
            }
        }
    }
    fn fill(
        &mut self,
        step: &Step,
        text: &str,
        target: Target,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<(), String> {
        self.fill_field(step, text, target, cancel, lease)
    }
}
