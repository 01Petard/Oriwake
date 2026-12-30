// [INPUT]: 窗口绑定和预检结果。
// [OUTPUT]: 路由读取工具及受保护动作。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl AgentBridge {
    // Bind to the focused window after a successful step. An observation that
    // follows a refused window change rebinds here and lifts the refusal.
    pub(super) fn refresh_window_binding(&mut self) {
        if self.pid <= 0 || !unsafe { controls::ax_ready() } {
            return;
        }
        let Ok(state) = controls::observe::focused_window(self.pid) else {
            return;
        };
        let app = unsafe { navigation::running_name(self.pid) }.unwrap_or_default();
        self.binding = Some(crate::desktop::binding::Binding::new(&app, &state));
        self.needs_rebind = false;
    }

    // Refusal text when this write would land outside the bound window.
    pub(super) fn window_binding_refusal(&mut self) -> Option<String> {
        if self.pid <= 0 || !unsafe { controls::ax_ready() } {
            return None;
        }
        let Ok(state) = controls::observe::focused_window(self.pid) else {
            return None;
        };
        let app = unsafe { navigation::running_name(self.pid) }.unwrap_or_default();
        let check = crate::desktop::binding::check(self.binding.as_ref(), &app, &state);
        let refusal = match check {
            crate::desktop::binding::Check::Same | crate::desktop::binding::Check::Unbound if !self.needs_rebind => {
                None
            }
            crate::desktop::binding::Check::Unbound => Some(
                "[WINDOW_CHANGED] 上一步被窗口变化拦截，目标窗口尚未重新观察；本步未执行。请先用 ui_inspect、screen_read 或 list_windows 重新观察当前窗口，再决定下一步。"
                    .to_owned(),
            ),
            other => crate::desktop::binding::refusal(&other, &app),
        };
        if refusal.is_some() {
            self.binding = None;
            self.needs_rebind = true;
        }
        refusal
    }

    // Keep the small amount of context the approval gate needs: which draft
    // was just pasted, and whether the newest observation showed a decision
    // dialog. The dialog text itself is never stored, only the boolean.
    pub(super) fn track_confirmation_context(
        &mut self,
        name: &str,
        args: &serde_json::Value,
        result: &Result<String, String>,
    ) {
        let Ok(text) = result else {
            return;
        };
        match name {
            "type_text" => {
                self.draft = args["text"].as_str().map(str::to_owned);
            }
            "key_press" => {
                let key = args["key"].as_str().unwrap_or("").to_ascii_lowercase();
                if matches!(key.as_str(), "return" | "enter" | "cmd+return" | "cmd+enter" | "escape") {
                    self.draft = None;
                }
            }
            "ui_inspect" | "screen_read" | "screen_task" | "ui_wait" | "ui_find" => {
                self.risk_dialog = crate::desktop::approval::dialog_risk(text);
            }
            _ => {}
        }
    }

    pub(super) fn record_write_protection(&mut self, error: &str) -> Option<String> {
        let Some(reason) = write_protection_reason(error).or_else(|| raw_write_protection_reason(error)) else {
            return None;
        };
        self.write_protection.get_or_insert(reason);
        Some(crate::harness::WRITE_PROTECTION_BLOCK.to_owned())
    }

    pub(super) fn protect_result(&mut self, result: Result<String, String>) -> Result<String, String> {
        let marker = match &result {
            Ok(receipt) => self.record_write_protection(receipt),
            Err(error) => self.record_write_protection(error),
        };
        match marker {
            Some(reason) => Err(reason),
            None => result,
        }
    }

    pub(super) fn call_inner(
        &mut self,
        name: &str,
        args: &serde_json::Value,
        cancel: &Cancel,
        preflight: CallPreflight,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<String, String> {
        self.cancel = cancel.clone();
        cancel.check()?;
        // Action speed controls the pause before each desktop write. Pure
        // reads are never slowed, so observation stays fresh.
        if !read_only_observation(name) {
            let pause = crate::conversation::guidance::action_pause_ms();
            if pause > 0 {
                wait_briefly(cancel, std::time::Duration::from_millis(pause))?;
            }
        }
        let checkpoint = cancel.dispatch_checkpoint();
        let CallPreflight {
            prepared,
            scroll,
            breaker_key,
            launch,
            action,
            inspect,
            write_slot: _,
        } = preflight;
        if inspect {
            self.observe_focus_changes();
        }
        if let Some((expression, expected_previous)) = prepared.calculator_args {
            let timing = crate::diagnostics::performance::Span::new("calculator_action");
            self.switch_app("Calculator", false, None, cancel, lease)?;
            timing.record("foreground", serde_json::json!({}));
            self.view = None;
            let tx = self.tx.clone();
            let id = self.id;
            let result = self.protect_result(controls::pilot::calculate(
                self.pid,
                self.screen,
                &expression,
                expected_previous.as_deref(),
                cancel,
                lease,
                |notice| {
                    let _ = tx.send(Event::ScopedNotice(id, cancel.clone(), notice));
                },
            ));
            self.revision += 1;
            self.set_pending(result.is_err() && cancel.dispatched_since(checkpoint));
            timing.record("complete", serde_json::json!({"ok":result.is_ok()}));
            if let Ok(receipt) = &result
                && let Some((_, value)) = receipt.rsplit_once(" = ")
            {
                let _ = self
                    .tx
                    .send(Event::VerifiedCalculation(id, cancel.clone(), value.to_owned()));
            }
            return result;
        }
        if let Some(content_only) = prepared.screen_content_only {
            self.screen_reads += 1;
            self.capture()?;
            let result = self.read_visible(content_only, cancel);
            let result = if content_only
                && prepared.screen_window_fallback
                && self.scroll_after.is_none()
                && result
                    .as_ref()
                    .is_err_and(|e| e.starts_with(controls::pilot::WEB_REGION_UNAVAILABLE))
            {
                cancel.check()?;
                self.read_visible(false, cancel)
                    .map(|text| format!("{text}\n网页正文区域无法唯一确认，本次读取的是同一目标窗口的可见文字。"))
            } else {
                result
            };
            return self.protect_result(result);
        }
        if let Some(query) = prepared.search_query {
            let previous_pending = self.pending;
            let browser = browser_search_target(args)?;
            self.switch_app(browser, true, Some(&query), cancel, lease)?;
            let receipt = self.browser_search_receipt(browser, &query, cancel);
            let result = self.protect_result(receipt);
            cancel.check()?;
            match &result {
                Ok(_text) => {
                    self.failures.remove(&breaker_key);
                    self.view = None;
                    self.set_pending(previous_pending);
                    self.revision += 1;
                }
                Err(_) => {
                    *self.failures.entry(breaker_key).or_insert(0) += 1;
                }
            }
            return result;
        }
        if let Some((lines, pages, true)) = scroll {
            let previous_pending = self.pending;
            self.set_pending(true);
            let receipt = self.scroll_read(args, lines, pages, cancel, lease);
            let result = self.protect_result(receipt);
            if result.is_err() && !cancel.dispatched_since(checkpoint) {
                self.set_pending(previous_pending);
            }
            return result;
        }
        if name == "screen_task" {
            let goal = trimmed_arg(args, "goal", "缺少操作目标")?;
            let image = screen_task_image(args)?;
            let previous_pending = self.pending;
            self.screen_tasks += 1;
            self.capture()?;
            // Never adopt a different process just because it came forward.
            let pid = self.pid;
            let screen = self.screen;
            let profile = self.profile.clone();
            let tx = self.tx.clone();
            let id = self.id;
            let usage = self.usage.clone();
            let mut notify = |notice: Notice| {
                if let Notice::Usage(u) = notice {
                    if let Ok(mut total) = usage.lock() {
                        total.prompt += u.prompt;
                        total.completion += u.completion;
                    }
                } else {
                    let _ = tx.send(Event::ScopedNotice(id, cancel.clone(), notice));
                }
            };
            let result = controls::pilot::run_with_receipt(
                pid,
                screen,
                profile,
                &goal,
                controls::pilot::Mode {
                    image,
                    read_only: previous_pending,
                    single_action: true,
                },
                cancel,
                lease,
                &mut notify,
            );
            let dispatched = cancel.dispatched_since(checkpoint);
            match result {
                Ok(run) => {
                    if let Some(reason) = self.record_write_protection(&run.message) {
                        return Err(reason);
                    }
                    self.last_action_receipt = Some(run.receipt);
                    self.set_pending(screen_task_pending_after_receipt(
                        previous_pending,
                        dispatched,
                        &run.receipt,
                    ));
                    self.view = None;
                    self.reset_screen();
                    self.revision += 1;
                    return Ok(screen_task_receipt_message(run.message, image, &run.receipt));
                }
                Err(error) => {
                    if let Some(reason) = self.record_write_protection(&error) {
                        return Err(reason);
                    }
                    let receipt = crate::native::video::ActionReceipt::default();
                    self.last_action_receipt = dispatched.then_some(receipt);
                    self.set_pending(screen_task_pending_after_receipt(
                        previous_pending,
                        dispatched,
                        &receipt,
                    ));
                    self.view = None;
                    self.reset_screen();
                    self.revision += 1;
                    return Err(error);
                }
            }
        }
        if !launch && !action && !inspect && !matches!(name, "ui_find" | "ui_wait") {
            return self.execute(name, args, cancel, lease);
        }
        if action {
            if action_requires_ready_observation(name) {
                if let Some(view) = self.view.as_ref() {
                    let baseline_ready = view.is_action_ready() && view.fingerprint() != 0;
                    let structure_current = if baseline_ready {
                        view.structure_matches(self.pid, view.fingerprint(), true, cancel)?
                    } else {
                        false
                    };
                    if !baseline_ready || !structure_current {
                        let reason = if !baseline_ready {
                            "当前窗口观察尚未完整稳定"
                        } else {
                            "窗口、焦点或控件结构已改变"
                        };
                        self.revision += 1;
                        let fresh = match controls::observe::read(self.pid, cancel, true) {
                            Ok(view) => view,
                            Err(error) if error.contains("已取消") => {
                                self.view = None;
                                self.revision += 1;
                                return Err(error);
                            }
                            Err(error) if error.contains("意图已更新") => {
                                self.view = None;
                                self.revision += 1;
                                return Err(error);
                            }
                            Err(error) => {
                                self.view = None;
                                self.revision += 1;
                                return Err(format!("{reason}，本步未执行。无法重新读取当前窗口：{error}"));
                            }
                        };
                        let fresh_complete =
                            observation_ready_for_action(fresh.stable, fresh.ready, fresh.partial, fresh.sparse);
                        let same_window = fresh.same_window_as(view);
                        let same_focus = fresh.same_focus_as(view);
                        let proceed = structure_retry_proceeds(name, fresh_complete, same_window, same_focus);
                        let summary = fresh.summary.clone();
                        self.view = None;
                        self.remember_view(fresh);
                        self.revision += 1;
                        if !proceed {
                            return Err(format!(
                                "{reason}，本步未执行。请根据最新窗口观察重新规划；{}。\n窗口观察：{summary}",
                                if fresh_complete {
                                    "观察现已稳定，可基于本结果重新决定下一步"
                                } else {
                                    "当前观察仍不完整，请先等待页面或控件就绪"
                                }
                            ));
                        }
                        // 语义重定位成立：最新完整观察仍是同一窗口（焦点型动作
                        // 还要求焦点元素未变），目标语义与模型规划时一致，直接
                        // 按本步执行，不再浪费一个模型回合重新规划。
                    }
                } else {
                    let view = match controls::observe::read(self.pid, cancel, true) {
                        Ok(view) => view,
                        Err(error) if error.contains("已取消") => {
                            self.revision += 1;
                            return Err(error);
                        }
                        Err(error) if error.contains("意图已更新") => {
                            self.revision += 1;
                            return Err(error);
                        }
                        Err(error) => {
                            self.revision += 1;
                            return Err(format!("尚未观察当前窗口，本步未执行。无法读取当前窗口：{error}"));
                        }
                    };
                    let complete = observation_ready_for_action(view.stable, view.ready, view.partial, view.sparse);
                    // 本任务此前已持有过可动作观察：视图为空只可能是上一步动作
                    // 造成的例行失效，而模型在上一步的工具结果里已经拿到过新鲜
                    // 的窗口观察。此时再强制报错只会烧掉一个模型回合，重规划所
                    // 依据的观察反而比手上这份更旧——直接按本步执行。
                    if complete && self.ever_action_ready {
                        self.remember_view(view);
                        self.revision += 1;
                    } else {
                        let summary = view.summary.clone();
                        self.remember_view(view);
                        self.revision += 1;
                        return Err(format!(
                            "尚未观察当前窗口，本步未执行。请根据控件重新规划。{}。\n窗口观察：{summary}",
                            if complete {
                                "最新观察已完整稳定"
                            } else {
                                "最新观察仍不完整，请等待页面或控件就绪"
                            }
                        ));
                    }
                }
            } else if self.view.is_none() {
                let view = controls::observe::read(self.pid, cancel, true)?;
                let summary = view.summary.clone();
                self.remember_view(view);
                self.revision += 1;
                return Err(format!(
                    "尚未观察当前窗口，本步未执行。请根据最新观察重新规划。\n窗口观察：{summary}"
                ));
            }
            self.reset_screen();
        }
        let previous_pending = self.pending;
        let mut read_evidence = false;
        if name == "type_text" {
            self.last_type_verified = false;
        }
        let request_read = read_content_requested(args);
        let result = if inspect && request_read {
            controls::observe::read_content(self.pid, cancel, args["expected_text"].as_str()).map(|(text, evidence)| {
                read_evidence = evidence;
                text
            })
        } else if inspect {
            Ok("已观察目标窗口".into())
        } else {
            self.execute(name, args, cancel, lease)
        };
        let result = self.protect_result(result);
        cancel.check()?;
        if result.is_ok() {
            self.failures.remove(&breaker_key);
        } else {
            *self.failures.entry(breaker_key).or_insert(0) += 1;
        }
        if launch && result.is_err() {
            self.view = None;
            return result;
        }
        // ui_type is a named-field write with a complete AXValue readback.
        // It must not fall through to the generic whole-window observer:
        // that scan is unnecessary after the exact readback and turns a
        // successful write into another pending verification round.
        if name == "ui_type" && crate::harness::exact_write_readback(name, &result) {
            self.set_pending(false);
            self.view = None;
            self.reset_screen();
            return result;
        }
        // A type_text write that returned an exact original/focused/full-window
        // AXValue readback is already verified. Do not run the generic focus-
        // only observer afterwards and downgrade that success to pending.
        if name == "type_text" && result.is_ok() && self.last_type_verified {
            self.set_pending(false);
            self.view = None;
            self.reset_screen();
            return result;
        }
        self.set_pending(pending_after_call(
            previous_pending,
            name,
            result.is_ok(),
            cancel.dispatched_since(checkpoint),
            self.last_plan_verified,
        ));
        let prior = self.view.take();
        let expected = if name == "type_text" {
            args["text"].as_str()
        } else {
            None
        };
        let observed = controls::observe::after(
            self.pid,
            cancel,
            prior.as_ref(),
            self.pending
                && action
                && result.is_ok()
                && !(name == "key_press" && read_content_requested(args) && args["expected_text"].is_string()),
            launch.then_some(name),
            expected,
        );
        if let Ok((view, _)) = &observed
            && let Some(reason) = self.record_write_protection(&view.summary)
        {
            return Err(reason);
        }
        if let Err(error) = &observed
            && let Some(reason) = self.record_write_protection(error)
        {
            return Err(reason);
        }
        // A capability block must remain the first line all the way to the
        // harness. Formatting it as an observation would hide the error code
        // and let the planner spend the remaining budget retrying equivalents.
        if let Err(error) = &observed
            && error.starts_with("[BLOCKED_")
        {
            return match &result {
                Err(original) if original.starts_with("[BLOCKED_") => Err(original.clone()),
                _ => Err(error.clone()),
            };
        }
        let mut feedback = match observed {
            Ok((view, changed)) => {
                if changed || prior.is_none() {
                    self.revision += 1;
                }
                if observation_verifies_pending(inspect, read_evidence, args["expected_text"].is_string()) {
                    self.set_pending(false);
                }
                let focus_verified = name == "key_press"
                    && result.is_ok()
                    && args["expected_focus"]
                        .as_str()
                        .is_some_and(|expected| view.is_action_ready() && exact_focus(&view.summary, expected.trim()))
                    && view.still_current(self.pid, true, cancel)?;
                if focus_verified {
                    self.set_pending(false);
                }
                let state = if focus_verified {
                    "已核实焦点位于指定控件。"
                } else if !action || result.is_err() {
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
                self.remember_view(view);
                detail
            }
            Err(e) if inspect => return Err(e),
            Err(e) => format!("\n窗口观察：暂时无法核实（{e}）"),
        };
        if name == "key_press" && result.is_ok() && read_content_requested(args) {
            match controls::observe::after_content(self.pid, cancel, args["expected_text"].as_str()) {
                Ok((content, evidence)) => {
                    if let Some(reason) = self.record_write_protection(&content) {
                        return Err(reason);
                    }
                    // Fresh evidence is returned to the planner for judgment;
                    // the executor does not certify the business outcome.
                    if evidence {
                        self.set_pending(false);
                    }
                    feedback.push_str(&format!("\n按键后文字观察：{content}"));
                }
                Err(_) if self.write_protection.is_some() => {
                    return Err(crate::harness::WRITE_PROTECTION_BLOCK.into());
                }
                Err(error) => {
                    if let Some(reason) = self.record_write_protection(&error) {
                        return Err(reason);
                    }
                    if error.starts_with("[BLOCKED_") {
                        return Err(error);
                    }
                    feedback.push_str("\n按键已提交，但无法读取结果文字；不要重复按键，请重新观察。");
                }
            }
        }
        cancel.check()?;
        match result {
            Ok(msg) => Ok(format!("{msg} {feedback}")),
            Err(e) if e.starts_with("[BLOCKED_") => Err(e),
            Err(e) => Err(format!("{e} {feedback}")),
        }
    }
}
