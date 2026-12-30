// [INPUT]: Tools调用与动作租约。
// [OUTPUT]: 发布执行阶段，检查操作条件并记录回执。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl crate::harness::Tools for AgentBridge {
    fn before_model(&mut self, scope: &Cancel) {
        let _ = self.tx.send(Event::Phase(
            scope.clone(),
            if self.pending {
                "等待模型核对上一步"
            } else {
                "等待模型给出下一步"
            },
        ));
        self.observe_model_target(scope);
        // Never queue speculative OCR behind a still-running native Vision
        // call. Keep at most one worker and one result per task.
        if self.prefetch.as_ref().is_some_and(|job| !job.finished()) {
            return;
        }
        self.prefetch = None;
        if self.pending || !self.desktop_active.load(Ordering::Acquire) || scope.check().is_err() {
            return;
        }
        self.prefetch = self
            .last_screen
            .as_ref()
            .and_then(|read| read.start_prefetch(self.screen, scope));
    }
    fn after_model(&mut self) {
        if let Some(job) = self.prefetch.as_ref() {
            job.stop();
        }
    }
    fn view_revision(&self) -> u64 {
        self.revision
    }
    fn needs_verification(&self) -> bool {
        self.pending || self.cancel.is_unknown()
    }
    fn intent_changed(&mut self, may_have_mutated: bool) {
        self.view = None;
        self.model_observation = None;
        self.revision += 1;
        self.reset_screen();
        self.open_presentation = false;
        self.pending |= may_have_mutated || self.cancel.is_unknown();
        self.resume_guard = false;
        self.progress.set_awaiting_verification(self.pending);
    }
    fn last_call_dispatched(&self) -> Option<bool> {
        Some(self.last_call_dispatched)
    }
    fn call(&mut self, name: &str, args: &serde_json::Value, cancel: &Cancel) -> Result<String, String> {
        let tool = desktop_tool_category(name);
        let timing = crate::diagnostics::performance::Span::new("desktop_tool");
        timing.record(
            "begin",
            serde_json::json!({"task_id":self.id,"job_id":self.task_id.get(),"revision":cancel.revision(),"tool":tool}),
        );
        self.cancel = cancel.clone();
        let _ = self.tx.send(Event::Phase(
            cancel.clone(),
            if read_only_observation(name) {
                "读取当前窗口"
            } else {
                "检查操作条件"
            },
        ));
        self.last_call_dispatched = false;
        self.last_plan_verified = false;
        self.last_action_receipt = None;
        self.progress.record_call(name, &clip(&args.to_string(), 96));
        let checkpoint = cancel.dispatch_checkpoint();
        // 历史任务的未核验状态不锁住新任务的导航。续作仍须先核验，导航也不解除写入保护。
        let fresh_navigation = !self.pending && matches!(name, "open_url" | "open_app");
        if self.resume_guard && !fresh_navigation && name != "list_running_apps" && !read_only_observation(name) {
            let error = "续作暂停点之前的动作尚未核对结果，本步未执行。请先用 ui_inspect、ui_find 或 screen_read 等只读观察确认它是否已生效，再决定下一步；不要重复提交。".to_owned();
            timing.record(
                "complete",
                serde_json::json!({
                    "task_id": self.id,
                    "tool": tool,
                    "ok": false,
                    "dispatched": false,
                    "pending": true,
                    "plan_verified": false,
                    "blocked": true,
                    "resume_guard": true,
                }),
            );
            return Err(error);
        }
        let prepared = match preflight_call(self, name, args, cancel) {
            Ok(prepared) => prepared,
            Err(error) => {
                let mut result = Err(error);
                if let Err(error) = &result
                    && let Some(reason) = self.record_write_protection(error)
                {
                    result = Err(reason);
                }
                self.last_call_dispatched = cancel.dispatched_since(checkpoint);
                timing.record(
                    "complete",
                    serde_json::json!({
                        "task_id":self.id,
                        "tool":tool,
                        "ok":false,
                        "dispatched":self.last_call_dispatched,
                        "pending":self.pending,
                        "plan_verified":false,
                        "blocked":result.as_ref().err().is_some_and(|error| error.lines().next().is_some_and(|line| line.trim_start().starts_with("[BLOCKED_"))),
                    }),
                );
                return result;
            }
        };
        // High-impact actions need the user's own decision. The gate sits
        // after deterministic argument validation and write protection, and
        // before the action slot or any native call, so a refused action has
        // no side effect. An approval covers exactly one matching call.
        // A write may only land in the window the last successful step worked
        // in. A switched document, a different app or two same-titled windows
        // refuse the action until the target is observed again; old
        // coordinates, controls and confirmations do not carry over.
        if prepared.write_slot
            && let Some(error) = self.window_binding_refusal()
        {
            // Refused before the action slot: nothing reached the desktop.
            self.last_call_dispatched = false;
            timing.record(
                "complete",
                serde_json::json!({
                    "task_id": self.id,
                    "tool": tool,
                    "ok": false,
                    "dispatched": false,
                    "pending": self.pending,
                    "plan_verified": false,
                    "blocked": true,
                    "window_binding": true,
                }),
            );
            return Err(error);
        }
        let app = if self.pid > 0 && matches!(name, "ui_click" | "ui_sequence" | "key_press" | "screen_task") {
            unsafe { navigation::running_name(self.pid) }.unwrap_or_default()
        } else {
            String::new()
        };
        let context = crate::desktop::approval::Context {
            app: &app,
            draft: self.draft.as_deref(),
            risk_dialog: self.risk_dialog,
        };
        if let Err(request) = approval_decision(&mut self.approved, name, args, &context) {
            let message = request.message();
            self.progress.set_approval(Some(request));
            timing.record(
                "complete",
                serde_json::json!({
                    "task_id": self.id,
                    "tool": tool,
                    "ok": false,
                    "dispatched": false,
                    "pending": self.pending,
                    "plan_verified": false,
                    "blocked": true,
                    "approval_required": true,
                }),
            );
            return Err(message);
        }
        // The confirmation was spent on this call; a second one asks again.
        self.progress.set_approval(None);
        let phase = match name {
            "open_app" | "switch_window" => "切换应用并核对前台窗口",
            "browser_search" | "open_url" => "打开网页并等待内容",
            "web_search" | "read_page" => "读取网页资料",
            "calculator_compute" => "计算并核对显示结果",
            "write_desktop_file" | "create_excel_chart" => "生成并核对文件",
            "ui_type" | "type_text" => "输入并读回文字",
            "ui_click" | "key_press" => "操作当前控件",
            _ if prepared.write_slot => "执行桌面操作",
            _ => "读取现场信息",
        };
        let _ = self.tx.send(Event::Phase(cancel.clone(), phase));
        let needs_slot = prepared.write_slot;
        let observes_window = prepared.launch || prepared.action;
        let prior_snapshot = self.view.as_ref().and_then(|view| view.snapshot());
        let verifies_scroll = prepared.scroll.is_some_and(|(_, _, read)| read);
        let observed_action =
            self.has_model_turn && matches!(name, "key_press" | "ui_click") && controls::focus::is_chrome(self.pid);
        let owned_lease = if needs_slot {
            cancel.check_write()?;
            let lease = if observed_action {
                self.model_observation
                    .clone()
                    .ok_or_else(|| crate::desktop::coordinator::STALE_OBSERVATION.to_owned())
                    .and_then(|permit| cancel.begin_observed_action(permit))
            } else {
                cancel.begin_action()
            };
            if lease
                .as_ref()
                .is_err_and(|error| error.starts_with(crate::desktop::coordinator::STALE_OBSERVATION))
            {
                self.reject_model_observation(&timing, None);
            }
            Some(lease?)
        } else {
            None
        };
        let mut guard = match owned_lease {
            Some(lease) => match ActionGuard::new(cancel, lease) {
                Ok(guard) => Some(guard),
                Err(error) => {
                    let _ = cancel.release_action(lease);
                    return Err(error);
                }
            },
            None => None,
        };
        let lease = match owned_lease {
            Some(lease) => lease,
            None => {
                crate::desktop::coordinator::ActionLease::Borrowed(crate::desktop::coordinator::ActionTicket::current(
                    cancel.session_id(),
                    cancel.task_id(),
                    cancel.intent_id(),
                ))
            }
        };
        // Desktop ownership is observable state, not part of argument
        // validation. Reads may claim it only after preflight succeeds; writes
        // may do so only after the write lock, action slot and guard are all
        // established. Every rejected path therefore leaves ownership intact.
        self.desktop_active.store(controls_desktop(name), Ordering::Release);
        let mut result = self.call_inner(name, args, cancel, prepared, lease);
        if observed_action
            && result
                .as_ref()
                .is_err_and(|error| error.contains(crate::desktop::coordinator::STALE_OBSERVATION))
        {
            self.reject_model_observation(&timing, Some(lease.ticket().action));
        }
        if let Err(error) = &result
            && let Some(reason) = self.record_write_protection(error)
        {
            result = Err(reason);
        } else if let Ok(receipt) = &result
            && let Some(reason) = self.record_write_protection(receipt)
        {
            result = Err(reason);
        }
        self.last_call_dispatched = cancel.dispatched_since(checkpoint);
        self.track_confirmation_context(name, args, &result);
        if result.is_ok() && name != "list_running_apps" {
            self.refresh_window_binding();
        }
        if resume_guard_discharged(self.resume_guard, name, result.is_ok()) {
            // The pause-time pending flag is discharged: what the fresh
            // observation saw is now the basis for the next step.
            self.resume_guard = false;
            self.progress.recovery_observed();
            self.set_pending(false);
        }
        // Keep only the tool's own report, never the untrusted window text
        // that follows it; this snapshot may be replayed to the model later.
        let settled = result
            .as_ref()
            .ok()
            .map(|text| text.split("\n窗口观察：").next().unwrap_or(text).to_owned());
        self.progress.record_result(settled.as_deref());
        self.progress
            .set_awaiting_verification(self.pending || cancel.is_unknown());
        if let Some(guard) = guard.as_mut() {
            let outcome = if result.is_ok() {
                ActionOutcome::Succeeded
            } else if cancel.is_unknown() || cancel.current_dispatched() {
                ActionOutcome::Unknown
            } else {
                ActionOutcome::Failed
            };
            // The coordinator clears the authorization snapshot on completion.
            // Hand off only the newly settled, post-dispatch view. The gate
            // checks task, intent, dispatch and snapshot identity atomically.
            let observation = if verifies_scroll {
                self.last_screen.as_ref().map(|read| read.snapshot())
            } else if observes_window && result.is_ok() && self.last_call_dispatched {
                self.view
                    .as_ref()
                    .filter(|view| view.is_action_ready())
                    .and_then(|view| view.snapshot())
                    .filter(|snapshot| Some(*snapshot) != prior_snapshot)
            } else {
                None
            };
            let _ = guard.finish_preserving_terminal(outcome, observation);
        }
        let _ = self.tx.send(Event::Phase(
            cancel.clone(),
            if self.needs_verification() {
                "操作已发出 · 待核验"
            } else if result.is_err() {
                "操作未完成 · 检查原因"
            } else {
                "已收到工具结果"
            },
        ));
        let first_line_blocked = result.as_ref().err().is_some_and(|error| {
            error
                .lines()
                .next()
                .is_some_and(|line| line.trim_start().starts_with("[BLOCKED_"))
        });
        let mut metrics = serde_json::json!({
            "task_id": self.id,
            "tool": tool,
            "ok": result.is_ok(),
            "dispatched": self.last_call_dispatched,
            "pending": self.pending,
            "plan_verified": self.last_plan_verified,
            "blocked": first_line_blocked,
        });
        if name == "browser_search" {
            metrics["page_read"] = serde_json::json!(
                result
                    .as_ref()
                    .is_ok_and(|text| { text.starts_with(BROWSER_SEARCH_READ_MARKER) })
            );
        }
        if name == "ui_inspect" {
            metrics["read_content"] = serde_json::json!(read_content_requested(args));
        }
        if name == "screen_task" {
            metrics["image"] = serde_json::json!(screen_task_image(args).unwrap_or(false));
            if let Some(receipt) = self.last_action_receipt {
                metrics["verification"] = serde_json::json!(receipt.verification.label());
                metrics["window_changed"] = serde_json::json!(receipt.window_changed);
                metrics["pixels_changed"] = serde_json::json!(receipt.pixels_changed);
                metrics["frame_changed"] = serde_json::json!(receipt.frame_changed);
                metrics["focus_changed"] = serde_json::json!(receipt.focus_changed);
            }
        }
        timing.record("complete", metrics);
        result
    }
}
