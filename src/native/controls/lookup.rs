// [INPUT]: AX控件树和目标标签。
// [OUTPUT]: 按扫描预算定位唯一目标。
// [POS]: 由 native/controls.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl Ax {
    pub(in crate::native) fn new(pid: i32, tx: UiSender, id: u64, screen: NSSize) -> Self {
        Self {
            pid,
            tx,
            id,
            screen,
            after: None,
            wait_baseline: None,
            wait_refreshed_at: None,
            wait_rechecked: false,
            wait_incomplete: false,
        }
    }

    pub(super) fn clear_wait_cache(&mut self) {
        self.wait_baseline = None;
        self.wait_refreshed_at = None;
        self.wait_rechecked = false;
        self.wait_incomplete = false;
    }

    pub(super) unsafe fn lookup(&self, step: &Step, cancel: &Cancel) -> Result<Option<(Target, Bounds)>, String> {
        let timing = crate::diagnostics::performance::Span::new("ax_lookup");
        let mut budget = ScanBudget::new();
        let mut expected_window: Option<Owned> = None;
        let result = loop {
            cancel.check()?;
            // Retrying must never follow the user into another app. WaLi's own
            // process is allowed because its overlay can briefly own focus.
            let front = active();
            if front != self.pid && front != std::process::id() as i32 {
                break Err("目标应用已离开前台，取消查找".into());
            }
            budget.begin_attempt();
            match self.lookup_inner(step, cancel, &mut budget, &mut expected_window)? {
                Some(hit) => break Ok(Some(hit)),
                None => {
                    if budget.started.elapsed() >= AX_LOOKUP_RETRY_BUDGET
                        || budget.started.elapsed() >= budget.max_duration
                    {
                        break Ok(None);
                    }
                    cancel.check()?;
                    std::thread::sleep(AX_LOOKUP_RETRY_INTERVAL);
                    cancel.check()?;
                }
            }
        };
        timing.record(
            "end",
            serde_json::json!({
                "nodes":budget.nodes,
                "roots":budget.roots,
                "unique":budget.unique_nodes(),
                "attempts":budget.attempts
            }),
        );
        result
    }

    // One bounded AX lookup without its own retry loop. `ui_wait` owns the
    // polling cadence and must not stack a 1.5-second retry inside every
    // 65-millisecond wait probe.
    pub(super) unsafe fn lookup_once(
        &self,
        step: &Step,
        cancel: &Cancel,
        budget: &mut ScanBudget,
        expected_window: &mut Option<Owned>,
    ) -> Result<Option<(Target, Bounds)>, String> {
        let timing = crate::diagnostics::performance::Span::new("ax_lookup");
        budget.begin_attempt();
        let result = self.lookup_inner(step, cancel, budget, expected_window);
        timing.record(
            "end",
            serde_json::json!({
                "nodes":budget.nodes,
                "roots":budget.roots,
                "unique":budget.unique_nodes(),
                "attempts":budget.attempts,
                "once":true
            }),
        );
        result
    }

    unsafe fn lookup_inner(
        &self,
        step: &Step,
        cancel: &Cancel,
        budget: &mut ScanBudget,
        expected_window: &mut Option<Owned>,
    ) -> Result<Option<(Target, Bounds)>, String> {
        if self.pid <= 0 || self.pid == std::process::id() as i32 {
            return Err("[BLOCKED_WINDOW_NOT_READY] 请先切换到目标应用，再唤起面板".into());
        }
        awaken_accessibility(self.pid);
        let ptr = AXUIElementCreateApplication(self.pid);
        if ptr.is_null() {
            return Err("[BLOCKED_APP_NOT_FOUND] 目标应用已退出".into());
        }
        let app = Owned(ptr);
        // AXIsProcessTrusted() can keep a stale "false" in a long-running
        // process after the user flips the toggle. Use the same live probe as
        // the permission panel (system-wide read is not -25211), never the
        // target app's reply: a freshly launched app may still be building its
        // window tree and return cannotComplete / timeout, which is not a
        // permission problem.
        if !ax_ready() {
            accessibility_ready();
            if !settled() {
                return Err("[BLOCKED_PERMISSION_AX] 请在系统设置 → 隐私与安全性 → 辅助功能中启用 WaLi-Skydive；若已开启仍未生效，请点电脑权限里的「重启应用」".into());
            }
        }
        // The messaging timeout must absorb a throttled target: a locked
        // session or occluded window serves AX replies slowly, and an 80 ms
        // cap turns valid controls into "没有位置/没有尺寸" failures.
        AXUIElementSetMessagingTimeout(app.0, 0.5);
        // Right after launch the target app may not have built its window tree
        // yet; give AXFocusedWindow a short grace period before giving up.
        let mut window = current_window(app.0)?;
        if window.is_none() {
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(900) {
                cancel.check()?;
                std::thread::sleep(Duration::from_millis(45));
                window = current_window(app.0)?;
                if window.is_some() {
                    break;
                }
            }
        }
        let Some(window) = window else {
            return Ok(None);
        };
        if let Some(expected) = expected_window {
            if !CFEqual(expected.0, window.0) {
                return Err("查找期间目标窗口发生变化，已取消操作".into());
            }
        } else {
            *expected_window = Some(Owned(CFRetain(window.0)));
        }
        let label = scene::target(&step.label);
        let anchor = scene::relation(&step.label).map(|v| v.0);
        let spatial = label != step.label;
        if label.is_empty() || anchor == Some("") || anchor == Some(label) {
            return Err("请明确参照文字和目标".into());
        }
        // An open menu lives outside the focused window's AX subtree, so a
        // plain window scan can never see its items (Calculator's view menu
        // 「科学」 was invisible here). Scan the focused window first; on a
        // miss, retry from menu roots: the app's other windows (the popup
        // itself), menu bars, AXMenu children of the app element and
        // AXShownMenu handles collected from buttons while scanning.
        let mut shown = Vec::new();
        let mut zones = Vec::new();
        let mut scan = self.scan_root(&window, step, cancel, &label, anchor, spatial, &mut shown, budget)?;
        zones.append(&mut scan.zones);
        let mut root = Owned(CFRetain(window.0));
        if scan.candidates.is_empty() {
            for candidate_root in menu_roots(app.0, window.0, std::mem::take(&mut shown)) {
                cancel.check()?;
                let mut retry = self.scan_root(
                    &candidate_root,
                    step,
                    cancel,
                    &label,
                    anchor,
                    spatial,
                    &mut shown,
                    budget,
                )?;
                zones.append(&mut retry.zones);
                if !retry.candidates.is_empty() {
                    scan = retry;
                    root = candidate_root;
                    break;
                }
            }
        }
        let mut candidates = scan.candidates;
        if spatial {
            let Some(hit) = scene::resolve(&zones, &step.label) else {
                return Ok(None);
            };
            candidates.retain(|(_, _, r)| *r == hit);
        }
        if candidates.len() > 1 {
            // Same-name duplicates: a human picks the most prominent one
            // actually on screen (baidu.com exposes two「百度一下」buttons
            // and the big one is the real search). Restrict to visible
            // controls, then keep the largest; only ties stay ambiguous.
            let on_screen = |f: &NSRect| {
                f.origin.x < self.screen.width
                    && f.origin.x + f.size.width > 0.
                    && f.origin.y < self.screen.height
                    && f.origin.y + f.size.height > 0.
            };
            let pool: Vec<usize> = (0..candidates.len()).filter(|&i| on_screen(&candidates[i].1)).collect();
            let pool: Vec<usize> = if pool.is_empty() {
                (0..candidates.len()).collect()
            } else {
                pool
            };
            let best = pool
                .iter()
                .map(|&i| (i, (candidates[i].1.size.width * candidates[i].1.size.height) as i64))
                .max_by_key(|&(_, a)| a)
                .expect("pool is non-empty");
            let winners: Vec<usize> = pool
                .into_iter()
                .filter(|&i| (candidates[i].1.size.width * candidates[i].1.size.height) as i64 == best.1)
                .collect();
            if winners.len() == 1 {
                let keep = best.0;
                candidates = vec![candidates.remove(keep)];
            } else {
                return Err("多个同名控件，请指定所在行或方向".into());
            }
        }
        let Some((node, frame, _)) = candidates.pop() else {
            // Generic input labels may resolve to the focused text element or
            // the window's single safe text editor. A concrete label that
            // failed lookup stays a miss so we never target an unrelated field.
            if step.op == Op::Type && allows_document_fallback(&step.label) {
                if let Some(hit) = self.document_target(&app, &window, step, cancel)? {
                    return Ok(Some(hit));
                }
            }
            return Ok(None);
        };
        // The window that actually contained the target: a menu item found in
        // a popup keeps that popup as its window, so hit() agrees later.
        let window = root;
        Self::finish_target(self.pid, &app, window, node, frame, step)
    }

    // Resolve a generic input request to a unique safe text target. The scan
    // is complete and stable, and rejects duplicate or hidden controls rather
    // than guessing the first editable node in the window.
    unsafe fn document_target(
        &self,
        app: &Owned,
        window: &Owned,
        step: &Step,
        cancel: &Cancel,
    ) -> Result<Option<(Target, Bounds)>, String> {
        let scan = stable_window_inventory(self.pid, app.0, window, cancel)?;
        if scan.protected {
            return Err("窗口中发现受保护字段，拒绝自动填写".into());
        }
        let [candidate] = scan.text_nodes.as_slice() else {
            return if scan.text_nodes.is_empty() {
                Ok(None)
            } else {
                Err(format!(
                    "窗口中有 {} 个文本编辑区，无法确认唯一目标",
                    scan.text_nodes.len()
                ))
            };
        };
        Self::finish_target(
            self.pid,
            app,
            Owned(CFRetain(window.0)),
            Owned(CFRetain(candidate.node.0)),
            candidate.frame,
            step,
        )
    }

    // Shared tail of lookup(): validate the node for the step's operation and
    // assemble the Target plus its bounds.
    unsafe fn finish_target(
        pid: i32,
        app: &Owned,
        window: Owned,
        node: Owned,
        frame: NSRect,
        step: &Step,
    ) -> Result<Option<(Target, Bounds)>, String> {
        let wanted = step.wanted();
        let value = wanted.and_then(|_| boolean(node.0, "AXValue"));
        // Chromium web checkboxes: AXValue reads as nothing yet accepts
        // writes — an idempotent set beats a blind toggle there.
        let set = if value.is_none() && wanted.is_some() {
            let mut writeable = 0;
            let key = ns("AXValue");
            if AXUIElementIsAttributeSettable(node.0, Retained::as_ptr(&key) as Obj, &mut writeable) == 0
                && writeable != 0
            {
                wanted
            } else {
                None
            }
        } else {
            None
        };
        let field = if step.op == Op::Type {
            let role = string(node.0, "AXRole");
            let key = ns("AXValue");
            let mut settable = 0;
            let enabled = boolean(node.0, "AXEnabled");
            let rc = AXUIElementIsAttributeSettable(node.0, Retained::as_ptr(&key) as Obj, &mut settable);
            let direct_write = rc == 0 && settable != 0;
            let value = string_value(node.0, "AXValue");
            let text = step.text.as_deref().ok_or("缺少要填写的文字")?;
            let window_frame = pilot::frame_of(window.0).ok_or("无法读取目标窗口位置")?;
            let identity = draft_field_identity(pid, Some(&window), window_frame, &node, frame);
            let owned = identity
                .as_ref()
                .zip(value.as_deref())
                .is_some_and(|(identity, value)| ledger_owner(identity, value));
            let plan = write_plan_for_owner(
                &role,
                enabled,
                observe::protected(node.0),
                direct_write,
                value.as_deref(),
                text,
                owned,
            );
            if !matches!(
                plan,
                WritePlan::NoOp
                    | WritePlan::DirectWrite
                    | WritePlan::ReadonlyPaste
                    | WritePlan::ReplaceOwnedDirect
                    | WritePlan::ReplaceOwnedPaste
            ) {
                return Err(write_plan_error(plan).into());
            }
            let value = value.ok_or("无法读取字段，已停止")?;
            Some(Field {
                focus: attr(app.0, "AXFocusedUIElement"),
                app: Owned(CFRetain(app.0)),
                value,
                frame,
                direct_write,
                identity,
            })
        } else {
            None
        };
        Ok(Some((
            Target {
                node,
                frame,
                window,
                value,
                set,
                field,
            },
            Bounds(frame.origin.x, frame.origin.y, frame.size.width, frame.size.height),
        )))
    }
    // Depth-first scan of one AX root for the step's target. Candidates carry
    // the node, its frame and a normalized region; zones hold every named
    // element for spatial resolution. Menu handles spotted on buttons are
    // collected for the menu-root retry in lookup().
    unsafe fn scan_root(
        &self,
        root: &Owned,
        step: &Step,
        cancel: &Cancel,
        label: &str,
        anchor: Option<&str>,
        spatial: bool,
        shown: &mut Vec<Owned>,
        budget: &mut ScanBudget,
    ) -> Result<Scan, String> {
        budget.roots += 1;
        let mut nodes = vec![Owned(CFRetain(root.0))];
        let mut candidates = Vec::new();
        let mut zones = Vec::new();
        while let Some(node) = nodes.pop() {
            cancel.check()?;
            match budget.admit_node(node.0)? {
                ScanAdmission::Duplicate => continue,
                ScanAdmission::Visit => {}
            }
            let role = string(node.0, "AXRole");
            // A button currently showing a popup exposes it here; plain
            // AXChildren descent does not reach menus opened this way.
            if matches!(role.as_str(), "AXButton" | "AXPopUpButton" | "AXMenuButton")
                && let Some(menu) = attr(node.0, "AXShownMenu")
            {
                shown.push(menu);
            }
            let supported = match step.op {
                Op::Enable | Op::Disable => role == "AXCheckBox",
                Op::Type => ax_text_role(&role),
                Op::Press => {
                    matches!(role.as_str(), "AXButton" | "AXLink" | "AXRadioButton" | "AXPopUpButton")
                        || matches!(
                            role.as_str(),
                            "AXStaticText" | "AXImage" | "AXGroup" | "AXCell" | "AXRow" | "AXMenuItem"
                        ) && has_action(node.0, "AXPress")
                }
                _ => {
                    ax_text_role(&role)
                        || matches!(
                            role.as_str(),
                            "AXButton"
                                | "AXCheckBox"
                                | "AXLink"
                                | "AXRadioButton"
                                | "AXPopUpButton"
                                | "AXMenuButton"
                                | "AXStaticText"
                                | "AXImage"
                        )
                        || (role == "AXMenuItem" && has_action(node.0, "AXPress"))
                }
            };
            let is_text = role == "AXStaticText";
            let can_anchor =
                anchor.is_some() && (is_text || matches!(role.as_str(), "AXButton" | "AXLink" | "AXCheckBox"));
            let (candidate, reference) = if supported || can_anchor {
                let title = string(node.0, "AXTitle");
                let desc = if title != label || can_anchor {
                    string(node.0, "AXDescription")
                } else {
                    String::new()
                };
                let value = if is_text {
                    string(node.0, "AXValue")
                } else {
                    String::new()
                };
                let placeholder = if text_role(&role) {
                    string(node.0, "AXPlaceholderValue")
                } else {
                    String::new()
                };
                let help = string(node.0, "AXHelp");
                let named = |name: &str| {
                    // 运算符标签两侧都归一：查询名「+」与按钮 desc「加」
                    // 映射到同一键。canon 只对别名生效，普通名原样返回。
                    let side = |v: &str| {
                        let c = op_label_canon(v);
                        c.to_owned()
                    };
                    let (name, t, d, v, h) = (side(name), side(&title), side(&desc), side(&value), side(&help));
                    t == name
                        || d == name
                        || v == name
                        || h == name
                        // A web field usually only exposes its placeholder
                        // (Chrome's AXTextArea: title/desc all empty, ph=
                        // "请输入备注") — accept a contained phrase so short
                        // labels like「备注」still reach the field. Ambiguous
                        // repeats still fail loudly via the duplicate check.
                        || (name.chars().count() >= 2 && placeholder.trim().contains(&name))
                };
                (supported && named(label), can_anchor && anchor.is_some_and(named))
            } else {
                (false, false)
            };
            if candidate || reference {
                if candidate && reference {
                    return Err("目标与参照重叠".into());
                }
                let mut f = NSRect::default();
                let p = attr(node.0, "AXPosition").ok_or("控件没有位置")?;
                let s = attr(node.0, "AXSize").ok_or("控件没有尺寸")?;
                if CFGetTypeID(p.0) != AXValueGetTypeID()
                    || CFGetTypeID(s.0) != AXValueGetTypeID()
                    || !AXValueGetValue(p.0, 1, (&mut f.origin as *mut NSPoint).cast())
                    || !AXValueGetValue(s.0, 2, (&mut f.size as *mut NSSize).cast())
                    || f.size.width <= 0.
                    || f.size.height <= 0.
                {
                    return Err("无法确定控件位置".into());
                }
                // Normalize AX points to bottom-left coordinates like Vision.
                let region = rect(
                    f.origin.x / self.screen.width,
                    1. - (f.origin.y + f.size.height) / self.screen.height,
                    f.size.width / self.screen.width,
                    f.size.height / self.screen.height,
                );
                if spatial {
                    zones.push(Region {
                        text: if candidate { label } else { anchor.unwrap() }.into(),
                        rect: region,
                    });
                }
                if candidate {
                    candidates.push((node, f, region));
                }
                continue;
            }
            if let Some(children) = attr(node.0, "AXChildren") {
                if CFGetTypeID(children.0) != CFArrayGetTypeID() {
                    return Err("无法读取控件列表".into());
                }
                let count: usize = msg_send![children.0, count];
                if count > budget.remaining_nodes().saturating_sub(nodes.len()) {
                    return Err(OBSERVATION_INCOMPLETE.into());
                }
                for i in 0..count {
                    let child: Obj = msg_send![children.0,objectAtIndex:i];
                    nodes.push(Owned(CFRetain(child)));
                }
            }
            // Open menus hang off bar items and items with submenus via the
            // AXMenu attribute, not AXChildren.
            if matches!(role.as_str(), "AXMenuBarItem" | "AXMenuItem")
                && let Some(menu) = attr(node.0, "AXMenu")
            {
                if nodes.len() >= budget.remaining_nodes() {
                    return Err(OBSERVATION_INCOMPLETE.into());
                }
                nodes.push(menu);
            }
        }
        Ok(Scan { candidates, zones })
    }
    pub(super) fn activate(
        &mut self,
        name: &str,
        launch: bool,
        baidu_query: Option<String>,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<(), String> {
        self.clear_wait_cache();
        let (tx, rx) = mpsc::channel();
        let before = video::current_frame();
        cancel.check()?;
        self.tx
            .send(Event::Switch(
                self.id,
                cancel.clone(),
                name.into(),
                launch,
                baidu_query,
                lease,
                tx,
            ))
            .map_err(|_| "界面已退出")?;
        // Main thread enforces the activation deadline and drops the reply on takeover.
        let pid = rx.recv().map_err(|_| "已取消切换")??;
        if pid != self.pid {
            self.after = Some(before)
        }
        self.pid = pid;
        self.clear_wait_cache();
        cancel.check()
    }
}
