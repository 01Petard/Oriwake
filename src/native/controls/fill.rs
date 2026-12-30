// [INPUT]: 编辑目标和动作租约。
// [OUTPUT]: 填写文本并核验实际字段值。
// [POS]: 由 native/controls.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
impl Ax {
    pub(super) fn fill_field(
        &mut self,
        step: &Step,
        text: &str,
        target: Target,
        cancel: &Cancel,
        lease: crate::desktop::coordinator::ActionLease,
    ) -> Result<(), String> {
        self.clear_wait_cache();
        objc2::rc::autoreleasepool(|_| unsafe {
            if step.text.as_deref() != Some(text) {
                return Err("填写文字与已规划步骤不一致，已取消填写".into());
            }
            let (now, _) = self.lookup(step, cancel)?.ok_or("原字段已消失")?;
            let before = target.field.ok_or("原字段无法核对")?;
            let field = now.field.ok_or("当前字段无法核对")?;
            if !CFEqual(target.node.0, now.node.0)
                || !CFEqual(target.window.0, now.window.0)
                || target.frame != now.frame
                || field.frame != before.frame
                || !same_element(before.focus.as_ref(), field.focus.as_ref())
                || !text_content_match(&before.value, &field.value, false).0
            {
                return Err("字段、焦点或字段内容已变化，已取消填写".into());
            }
            let front = active();
            if front != self.pid && front != std::process::id() as i32 {
                return Err("目标应用已离开前台，已取消填写".into());
            }
            let owned_identity = field.owned().cloned();
            let current_role = string(now.node.0, "AXRole");
            let current_value = string_value(now.node.0, "AXValue");
            let current_owned = current_value
                .as_deref()
                .zip(owned_identity.as_ref())
                .is_some_and(|(value, identity)| ledger_owner(identity, value));
            let plan = write_plan_for_owner(
                &current_role,
                boolean(now.node.0, "AXEnabled"),
                observe::protected(now.node.0),
                field.direct_write,
                current_value.as_deref(),
                text,
                current_owned,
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
            let key = ns("AXValue");
            let value = ns(text);
            cancel.check()?;
            if plan == WritePlan::NoOp {
                return Ok(());
            }
            let window_frame = pilot::frame_of(now.window.0).ok_or("无法读取目标窗口位置，已取消填写")?;
            if matches!(plan, WritePlan::ReadonlyPaste | WritePlan::ReplaceOwnedPaste) {
                let role = string(now.node.0, "AXRole");
                let before_value = before.value.clone();
                // Re-run the unique target lookup before focusing so a second
                // safe-looking editor that appeared after the first scan is
                // never chosen by position alone.
                let (current, _) = self.lookup(step, cancel)?.ok_or("原字段已消失")?;
                let current_field = current.field.ok_or("当前字段无法核对")?;
                if !CFEqual(now.node.0, current.node.0)
                    || !CFEqual(now.window.0, current.window.0)
                    || current.frame != now.frame
                    || current_field.direct_write
                    || current_field.value != before_value
                    || (matches!(plan, WritePlan::ReplaceOwnedPaste)
                        && current_field.owned() != owned_identity.as_ref())
                {
                    return Err("目标字段状态已变化，已取消填写".into());
                }
                let focused = focus_readonly_paste_target(
                    self.pid,
                    field.app.0,
                    &now.window,
                    window_frame,
                    &now.node,
                    now.frame,
                    &role,
                    &before_value,
                    text,
                    owned_identity.as_ref(),
                    cancel,
                )?;
                // Focusing can cause an app to rebuild its AX tree. The
                // strict helper re-runs a bounded unique window scan and every
                // safety predicate immediately before the single paste.
                if !strict_readonly_paste_target(
                    self.pid,
                    field.app.0,
                    &now.window,
                    window_frame,
                    &focused,
                    now.frame,
                    &role,
                    &before_value,
                    text,
                    owned_identity.as_ref(),
                    cancel,
                )? {
                    return Err("粘贴前目标字段状态已变化，已取消填写".into());
                }
                pilot::replace_paste(self.pid, text, cancel, lease)?;
                let readback = verify_pasted_text(
                    self.pid,
                    field.app.0,
                    Some(&now.window),
                    window_frame,
                    &focused,
                    &focused,
                    now.frame,
                    &before_value,
                    text,
                    cancel,
                )?;
                record_owned_readback(self.pid, Some(&now.window), window_frame, &readback);
                return Ok(());
            }
            cancel.mark_dispatched(lease)?;
            let result = AXUIElementSetAttributeValue(
                now.node.0,
                Retained::as_ptr(&key) as Obj,
                Retained::as_ptr(&value) as Obj,
            );
            if result != 0 {
                return Err(format!(
                    "AX 写入返回错误 {result}，填写结果未知；已停止且不会改用键盘重试，请核对字段"
                ));
            }
            let started_at = Instant::now();
            let deadline = started_at + Duration::from_millis(READBACK_DEADLINE_MS);
            let mut last_identity_check = Instant::now();
            let mut schedule = ReadbackSchedule::default();
            let mut last_readback: Option<TextReadback> = None;
            loop {
                cancel.check()?;
                let mut same_target = true;
                if last_identity_check.elapsed() >= Duration::from_millis(250) {
                    same_target = match self.lookup(step, cancel) {
                        Ok(Some((current, _))) => {
                            CFEqual(now.node.0, current.node.0)
                                && CFEqual(now.window.0, current.window.0)
                                && current.frame == now.frame
                                && current.field.as_ref().is_some_and(|current| {
                                    current.frame == field.frame
                                        && same_element(field.focus.as_ref(), current.focus.as_ref())
                                })
                        }
                        Ok(None) => false,
                        Err(error) if error == "已取消" => return Err(error),
                        Err(_) => false,
                    };
                    last_identity_check = Instant::now();
                }
                let state_changed = !same_target
                    || fill_state_changed(
                        self.pid,
                        field.app.0,
                        Some(&now.window),
                        window_frame,
                        &now.node,
                        now.frame,
                        field.focus.as_ref(),
                        cancel,
                    )?;
                let actual = string_value(now.node.0, "AXValue").unwrap_or_default();
                let allow_extra_line_breaks = string(now.node.0, "AXRole") == "AXTextArea";
                let classified = classify_fill(text, &before.value, &actual, state_changed, allow_extra_line_breaks);
                if classified.category == FillMismatch::Exact {
                    let readback = original_exact_readback(
                        self.pid,
                        field.app.0,
                        Some(&now.window),
                        window_frame,
                        &now.node,
                        text,
                    );
                    record_owned_readback(self.pid, Some(&now.window), window_frame, &readback);
                    record_text_readback("success", &readback);
                    return cancel.check();
                }
                // Rich editors can replace the focused AX node as soon as
                // they accept a long write. Scan the same window at a bounded
                // cadence and accept only one exact, unprotected editable
                // value; prefixes, foreign values, moved windows and
                // background apps remain terminal.
                let scan = schedule.decide(
                    classified.category,
                    before.value.is_empty(),
                    readback_elapsed_ms(started_at),
                );
                if scan != ReadbackScan::None {
                    let readback = confirm_written_text(
                        self.pid,
                        field.app.0,
                        Some(&now.window),
                        window_frame,
                        &now.node,
                        now.node.0,
                        text,
                        cancel,
                    )?;
                    schedule.finish_scan(readback_elapsed_ms(started_at));
                    if readback.confirmed {
                        record_owned_readback(self.pid, Some(&now.window), window_frame, &readback);
                        record_text_readback("success", &readback);
                        return cancel.check();
                    }
                    last_readback = Some(readback);
                }
                if Instant::now() >= deadline {
                    if !schedule.final_scan_done() {
                        let readback = confirm_written_text(
                            self.pid,
                            field.app.0,
                            Some(&now.window),
                            window_frame,
                            &now.node,
                            now.node.0,
                            text,
                            cancel,
                        )?;
                        schedule.finish_scan(READBACK_DEADLINE_MS);
                        if readback.confirmed {
                            record_owned_readback(self.pid, Some(&now.window), window_frame, &readback);
                            record_text_readback("success", &readback);
                            return cancel.check();
                        }
                        last_readback = Some(readback);
                    }
                    // A setter that returned success without exact readback
                    // is terminal. Never paste a second copy over an outcome
                    // whose state cannot be trusted.
                    if let Some(readback) = &last_readback {
                        record_text_readback("final", readback);
                    }
                    return Err(format_fill_error(classified, text));
                }
                let pause = Duration::from_millis(40).min(deadline.saturating_duration_since(Instant::now()));
                if !pause.is_zero() {
                    std::thread::sleep(pause);
                }
            }
        })
    }
}
