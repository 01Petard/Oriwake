// [INPUT]: 焦点与粘贴前扫描结果。
// [OUTPUT]: 校验粘贴路径和最终读回。
// [POS]: 由 native/controls.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

/// Verify the one permitted paste fallback. It never pastes a second time:
/// delayed original-node updates and replaced rich-editor nodes are handled
/// by the same sticky readback schedule used by the direct AX write path.
pub(in crate::native) unsafe fn verify_pasted_text(
    pid: i32,
    app: Obj,
    window: Option<&Owned>,
    window_frame: NSRect,
    focus: &Owned,
    node: &Owned,
    node_frame: NSRect,
    before: &str,
    text: &str,
    cancel: &Cancel,
) -> Result<TextReadback, String> {
    let started_at = Instant::now();
    let deadline = started_at + Duration::from_millis(READBACK_DEADLINE_MS);
    let mut schedule = ReadbackSchedule::default();
    let mut last_readback: Option<TextReadback> = None;
    loop {
        cancel.check()?;
        let state_changed = fill_state_changed(pid, app, window, window_frame, node, node_frame, Some(focus), cancel)?;
        let actual = string_value(node.0, "AXValue").unwrap_or_default();
        let allow_extra_line_breaks = string(node.0, "AXRole") == "AXTextArea";
        let classified = classify_fill(text, before, &actual, state_changed, allow_extra_line_breaks);
        if classified.category == FillMismatch::Exact {
            let readback = original_exact_readback(pid, app, window, window_frame, focus, text);
            record_text_readback("success", &readback);
            return Ok(readback);
        }
        let scan = schedule.decide_after_paste(classified.category, readback_elapsed_ms(started_at));
        if scan != ReadbackScan::None {
            let readback = confirm_written_text(pid, app, window, window_frame, focus, node.0, text, cancel)?;
            schedule.finish_scan(readback_elapsed_ms(started_at));
            if readback.confirmed {
                record_text_readback("success", &readback);
                return Ok(readback);
            }
            last_readback = Some(readback);
        }
        if Instant::now() >= deadline {
            if !schedule.final_scan_done() {
                let readback = confirm_written_text(pid, app, window, window_frame, focus, node.0, text, cancel)?;
                schedule.finish_scan(READBACK_DEADLINE_MS);
                if readback.confirmed {
                    record_text_readback("success", &readback);
                    return Ok(readback);
                }
                last_readback = Some(readback);
            }
            if let Some(readback) = &last_readback {
                record_text_readback("final", readback);
            }
            return Err(format!(
                "粘贴后{}；结果不确定，请核对字段",
                format_fill_reason(classified, text)
            ));
        }
        let pause = Duration::from_millis(40).min(deadline.saturating_duration_since(Instant::now()));
        if !pause.is_zero() {
            std::thread::sleep(pause);
        }
    }
}

// `may_paste_after_strict_scan` remains as a decision predicate covered by
// unit tests. The live direct-write path intentionally has no second paste
// actuator: once AXValue submission has crossed the boundary, an uncertain
// readback stays terminal instead of replaying the write through the keyboard.

struct PasteCandidate {
    pub(super) node: Owned,
    pub(super) frame: NSRect,
    pub(super) role: String,
    pub(super) value: String,
    pub(super) identity: Option<DraftFieldIdentity>,
    pub(super) direct_write: bool,
    pub(super) enabled: Option<bool>,
    pub(super) protected: bool,
}

pub(in crate::native) unsafe fn ax_value_directly_writable(node: Obj) -> bool {
    let key = ns("AXValue");
    let mut settable = 0u8;
    AXUIElementIsAttributeSettable(node, Retained::as_ptr(&key) as Obj, &mut settable) == 0 && settable != 0
}

/// Re-scan the target window and require exactly one unprotected text node
/// with the expected role, frame and field identity. A same-shape replacement
/// node is accepted, but a second field, a moved editor, a changed value or a
/// stale ownership claim is not.
unsafe fn unique_readonly_paste_candidate(
    pid: i32,
    app: Obj,
    window: &Owned,
    window_frame: NSRect,
    expected_node: &Owned,
    expected_role: &str,
    expected_frame: NSRect,
    target: &str,
    before: &str,
    owned_identity: Option<&DraftFieldIdentity>,
    cancel: &Cancel,
) -> Result<PasteCandidate, String> {
    cancel.check()?;
    if !ax_text_role(expected_role) {
        return Err("目标不是普通文本编辑区".into());
    }
    let current = current_window(app).ok().flatten();
    if !current.as_ref().is_some_and(|current| CFEqual(current.0, window.0))
        || pilot::frame_of(window.0) != Some(window_frame)
    {
        return Err("目标窗口已变化".into());
    }
    let expected_identity = draft_field_identity(pid, Some(window), window_frame, expected_node, expected_frame);
    let scan = stable_window_inventory(pid, app, window, cancel)?;
    if scan.protected {
        return Err("窗口中发现受保护字段，拒绝自动粘贴".into());
    }
    let candidates: Vec<&WindowTextNode> = scan
        .text_nodes
        .iter()
        .filter(|candidate| {
            candidate.role == expected_role
                && candidate.frame == expected_frame
                && candidate.enabled != Some(false)
                && !candidate.protected
        })
        .collect();
    let current = current_window(app).ok().flatten();
    let unchanged = current.as_ref().is_some_and(|current| CFEqual(current.0, window.0))
        && pilot::frame_of(window.0) == Some(window_frame);
    if !unchanged {
        return Err("扫描粘贴目标期间窗口已变化".into());
    }
    let [candidate] = candidates.as_slice() else {
        return Err(if candidates.is_empty() {
            "粘贴目标已变化或不再存在".into()
        } else {
            "发现多个同形状的安全文本目标，已停止粘贴".into()
        });
    };
    let candidate = *candidate;
    let ledger_matches = candidate.identity.as_ref().is_some_and(|identity| {
        owned_identity.is_some_and(|owned| identity == owned) && ledger_owner(identity, &candidate.value)
    });
    let proven_field = expected_identity
        .as_ref()
        .is_some_and(|identity| candidate.identity.as_ref() == Some(identity));
    if !proven_field {
        return Err("粘贴目标的字段身份与预期不一致".into());
    }
    if candidate.value != before {
        return Err("粘贴目标内容已变化".into());
    }
    if !readonly_paste_preconditions(
        candidate.direct_write,
        &candidate.value,
        target,
        &candidate.role,
        candidate.enabled,
        candidate.protected,
        candidate.identity.as_ref(),
        owned_identity,
        ledger_matches,
    ) {
        return Err("粘贴目标不满足草稿归属或输入安全条件".into());
    }
    Ok(PasteCandidate {
        node: Owned(CFRetain(candidate.node.0)),
        frame: candidate.frame,
        role: candidate.role.clone(),
        value: candidate.value.clone(),
        identity: candidate.identity.clone(),
        direct_write: candidate.direct_write,
        enabled: candidate.enabled,
        protected: candidate.protected,
    })
}

/// Focus a verified read-only empty text target without crossing the paste
/// mutation boundary. The AXFocused write is not a content mutation and does
/// not call mark_dispatched.
pub(in crate::native) unsafe fn focus_readonly_paste_target(
    pid: i32,
    app: Obj,
    window: &Owned,
    window_frame: NSRect,
    expected_node: &Owned,
    expected_frame: NSRect,
    expected_role: &str,
    before: &str,
    target: &str,
    owned_identity: Option<&DraftFieldIdentity>,
    cancel: &Cancel,
) -> Result<Owned, String> {
    cancel.check()?;
    let identity = draft_field_identity(pid, Some(window), window_frame, expected_node, expected_frame);
    let ledger_matches = identity
        .as_ref()
        .zip(owned_identity)
        .is_some_and(|(identity, owned)| identity == owned && ledger_owner(identity, before));
    if !readonly_paste_preconditions(
        ax_value_directly_writable(expected_node.0),
        before,
        target,
        expected_role,
        boolean(expected_node.0, "AXEnabled"),
        observe::protected(expected_node.0),
        identity.as_ref(),
        owned_identity,
        ledger_matches,
    ) {
        return Err("目标字段不满足安全粘贴条件".into());
    }
    let front = active();
    if front != pid && front != std::process::id() as i32 {
        return Err("目标应用已离开前台，未执行聚焦".into());
    }
    let current = current_window(app).ok().flatten();
    if !current.as_ref().is_some_and(|current| CFEqual(current.0, window.0))
        || pilot::frame_of(window.0) != Some(window_frame)
    {
        return Err("目标窗口已变化，未执行聚焦".into());
    }
    let candidate = unique_readonly_paste_candidate(
        pid,
        app,
        window,
        window_frame,
        expected_node,
        expected_role,
        expected_frame,
        target,
        before,
        owned_identity,
        cancel,
    )?;
    let already_focused = attr(app, "AXFocusedUIElement").is_some_and(|focus| CFEqual(focus.0, candidate.node.0));
    if !already_focused {
        let key = ns("AXFocused");
        let result = AXUIElementSetAttributeValue(candidate.node.0, Retained::as_ptr(&key) as Obj, kCFBooleanTrue);
        if result != 0 {
            return Err(format!("聚焦只读输入区失败（AX 错误 {result}），未执行粘贴"));
        }
    }
    let deadline = Instant::now() + Duration::from_millis(900);
    loop {
        cancel.check()?;
        let front = active();
        if front != pid && front != std::process::id() as i32 {
            return Err("聚焦后目标应用已离开前台，未执行粘贴".into());
        }
        let current = current_window(app).ok().flatten();
        if !current.as_ref().is_some_and(|current| CFEqual(current.0, window.0))
            || pilot::frame_of(window.0) != Some(window_frame)
        {
            return Err("聚焦后目标窗口已变化，未执行粘贴".into());
        }
        let focus = attr(app, "AXFocusedUIElement");
        if focus.as_ref().is_some_and(|focus| CFEqual(focus.0, candidate.node.0)) {
            let value = string_value(candidate.node.0, "AXValue").ok_or("无法读取字段")?;
            let current_identity =
                draft_field_identity(pid, Some(window), window_frame, &candidate.node, candidate.frame);
            let ledger_matches = candidate.identity.as_ref().is_some_and(|identity| {
                current_identity.as_ref() == Some(identity)
                    && owned_identity.is_some_and(|owned| identity == owned)
                    && ledger_owner(identity, &value)
            });
            if !readonly_paste_preconditions(
                ax_value_directly_writable(candidate.node.0),
                &value,
                target,
                &candidate.role,
                boolean(candidate.node.0, "AXEnabled"),
                observe::protected(candidate.node.0),
                current_identity.as_ref(),
                owned_identity,
                ledger_matches,
            ) {
                return Err("聚焦后输入区发生变化，未执行粘贴".into());
            }
            return Ok(candidate.node);
        }
        if Instant::now() >= deadline {
            return Err("未确认只读输入区获得焦点，未执行粘贴".into());
        }
        std::thread::sleep(Duration::from_millis(35));
    }
}

/// Final unique-scan gate immediately before Cmd+A/Cmd+V.
pub(in crate::native) unsafe fn strict_readonly_paste_target(
    pid: i32,
    app: Obj,
    window: &Owned,
    window_frame: NSRect,
    focused: &Owned,
    expected_frame: NSRect,
    expected_role: &str,
    before: &str,
    target: &str,
    owned_identity: Option<&DraftFieldIdentity>,
    cancel: &Cancel,
) -> Result<bool, String> {
    cancel.check()?;
    let front = active();
    if front != pid && front != std::process::id() as i32 {
        return Ok(false);
    }
    let current = current_window(app).ok().flatten();
    if !current.as_ref().is_some_and(|current| CFEqual(current.0, window.0))
        || pilot::frame_of(window.0) != Some(window_frame)
    {
        return Ok(false);
    }
    let actual_focus = attr(app, "AXFocusedUIElement");
    if !actual_focus.as_ref().is_some_and(|focus| CFEqual(focus.0, focused.0)) {
        return Ok(false);
    }
    let candidate = unique_readonly_paste_candidate(
        pid,
        app,
        window,
        window_frame,
        focused,
        expected_role,
        expected_frame,
        target,
        before,
        owned_identity,
        cancel,
    )?;
    if !CFEqual(candidate.node.0, focused.0) {
        return Ok(false);
    }
    let value = string_value(focused.0, "AXValue").ok_or("无法读取字段")?;
    let identity = draft_field_identity(pid, Some(window), window_frame, focused, expected_frame);
    let ledger_matches = identity.as_ref().is_some_and(|identity| {
        owned_identity.is_some_and(|owned| identity == owned) && ledger_owner(identity, &value)
    });
    Ok(readonly_paste_preconditions(
        ax_value_directly_writable(focused.0),
        &value,
        target,
        &candidate.role,
        boolean(focused.0, "AXEnabled"),
        observe::protected(focused.0),
        identity.as_ref(),
        owned_identity,
        ledger_matches,
    ) && candidate.value == before
        && candidate.identity == identity
        && candidate.direct_write == ax_value_directly_writable(focused.0)
        && candidate.enabled == boolean(focused.0, "AXEnabled")
        && candidate.protected == observe::protected(focused.0))
}

pub(in crate::native) fn format_fill_reason(result: FillResult, expected: &str) -> String {
    match result.category {
        FillMismatch::Exact => "AXValue 与预期完全一致".into(),
        FillMismatch::Unchanged => "字段仍保持原值，未收到可验证的写入结果".into(),
        FillMismatch::Prefix => "只写入部分前缀文字，未达到完整预期值".into(),
        FillMismatch::UnknownNonEmpty => format!(
            "读回非空内容与预期不一致（预期 {} 字，实际 {} 字，首个差异位置 {:?}）",
            result.expected_chars, result.actual_chars, result.first_diff
        ),
        FillMismatch::Empty => format!(
            "读回空值，未达到完整预期值（预期 {} 行{}，实际 {} 行{}；首个差异位置 {:?}）",
            result.expected_lines,
            if expected.contains('\r') { "，含 CR" } else { "" },
            result.actual_lines,
            if expected.ends_with(['\n', '\r']) {
                "，含尾部换行"
            } else {
                ""
            },
            result.first_diff
        ),
        FillMismatch::StateChanged => "填写后目标窗口、焦点或应用状态已变化，结果不确定".into(),
    }
}

pub(in crate::native) fn format_fill_error(result: FillResult, expected: &str) -> String {
    format!(
        "未能精确读回预期文字：{}；已停止，请核对字段",
        format_fill_reason(result, expected)
    )
}
