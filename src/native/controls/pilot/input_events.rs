// [INPUT]: CGEvent、焦点与动作租约。
// [OUTPUT]: 派发经验证的键鼠和粘贴事件。
// [POS]: 由 native/controls/pilot.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

pub(super) unsafe fn post(pid: i32, ev: Obj, flags: u64, cancel: &Cancel, lease: ActionLease) -> Result<(), String> {
    if ev.is_null() {
        return Err("无法生成输入事件".into());
    }
    let ev = Owned(ev);
    CGEventSetFlags(ev.0, flags);
    CGEventSetIntegerValueField(ev.0, 42, EVENT_TAG);
    cancel.check()?;
    if !frontmost(pid) {
        return Err("输入目标已离开前台，事件未提交".into());
    }
    require_event_permission()?;
    cancel.mark_dispatched(lease)?;
    CGEventPost(1, ev.0);
    Ok(())
}

// Cleanup and pointer-motion events are part of an already-started native
// action. They must be posted even after cancellation so keys/buttons do not
// remain down, but they never advance the commit ticket a second time.
pub(super) unsafe fn post_raw(pid: i32, ev: Obj, flags: u64, _cancel: &Cancel) -> Result<(), String> {
    if ev.is_null() {
        return Err("无法生成输入事件".into());
    }
    let ev = Owned(ev);
    post_session(pid, &ev, flags, None)
}

// The caller retains ownership throughout the post, including failed checks.
unsafe fn post_session(pid: i32, ev: &Owned, flags: u64, target: Option<NSPoint>) -> Result<(), String> {
    CGEventSetFlags(ev.0, flags);
    CGEventSetIntegerValueField(ev.0, 42, EVENT_TAG);
    if !frontmost(pid) {
        return Err("输入目标已离开前台，事件未提交".into());
    }
    if target.is_some_and(|at| active() != pid || visible_owner(at) != Some(pid)) {
        return Err("输入目标被遮挡或已离开前台，事件未提交".into());
    }
    CGEventPost(1, ev.0);
    Ok(())
}

pub(in crate::native::controls) const EVENT_TAG: i64 = 0x57414c49;
// Select-all then paste. This must never include Return (36): a failed
// selection or a rich editor that submits on newline would execute an
// unrequested send. Keeping the key sequence in one const lets tests lock the
// exact mutation boundary.
pub(super) const REPLACE_PASTE_KEYS: [u16; 2] = [0, 9];
// Catalyst menu items ignore AXPress (silent no-op), and a per-process post
// never reaches the menu-tracking loop. Move + click at the session tap is
// the reliable activation path; coordinates come from AX, already accurate.
pub(in crate::native) unsafe fn cg_click(
    pid: i32,
    at: NSPoint,
    cancel: &Cancel,
    lease: ActionLease,
) -> Result<(), String> {
    click_if_visible(pid, at, cancel, lease, || {
        (visible_owner(at) == Some(pid))
            .then_some(())
            .ok_or_else(|| "目标点被其他窗口遮挡，点击未提交".into())
    })
}

pub(in crate::native) fn tracking_click(
    pid: i32,
    window: CgWindow,
    at: NSPoint,
    cancel: &Cancel,
    lease: ActionLease,
    verify_pixels: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    objc2::rc::autoreleasepool(|_| unsafe {
        click_if_visible(pid, at, cancel, lease, || {
            let visible = on_screen_windows()
                .into_iter()
                .find(|&(owner, layer, alpha, _, frame)| {
                    owner > 0 && layer == 0 && alpha > 0. && point_inside(frame, at)
                })
                .is_some_and(|(owner, _, _, id, frame)| owner == pid && CgWindow { id, frame } == window);
            if !visible {
                return Err("目标点不在原来的前台窗口，点击未提交".into());
            }
            verify_pixels()
        })
    })
}

unsafe fn click_if_visible(
    pid: i32,
    at: NSPoint,
    cancel: &Cancel,
    lease: ActionLease,
    verify: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    cancel.check()?;
    if active() != pid {
        return Err("目标应用已离开前台，点击未提交".into());
    }
    verify()?;
    let event = |kind| {
        let event = CGEventCreateMouseEvent(NIL, kind, at, 0);
        (!event.is_null()).then(|| Owned(event)).ok_or("无法生成鼠标事件")
    };
    let move_ev = event(5)?;
    let down_ev = event(1)?;
    let up_ev = event(2)?;
    CGEventSetIntegerValueField(down_ev.0, 1, 1);
    CGEventSetIntegerValueField(up_ev.0, 1, 1);
    // One irreversible boundary covers the complete gesture. No native event
    // reaches the session until this exact ticket has been accepted.
    require_event_permission()?;
    cancel.mark_dispatched(lease)?;
    post_session(pid, &move_ev, 0, None)?;
    cancel.check()?;
    if active() != pid {
        return Err("鼠标已移动，目标已变化，未按下鼠标".into());
    }
    verify()?;
    post_session(pid, &down_ev, 0, None)?;
    // A posted down needs its matching release even after cancellation.
    post_session(pid, &up_ev, 0, None)
}
pub(super) unsafe fn scroll_session(
    pid: i32,
    at: NSPoint,
    lines: i32,
    cancel: &Cancel,
    lease: ActionLease,
) -> Result<(), String> {
    let verify = || -> Result<(), String> {
        cancel.check()?;
        if !frontmost(pid) || visible_owner(at) != Some(pid) {
            return Err("滚动目标被遮挡或已离开前台，未提交滚轮事件".into());
        }
        Ok(())
    };
    verify()?;
    let wheel = CGEventCreateScrollWheelEvent2(NIL, 1, 1, lines, 0, 0);
    if wheel.is_null() {
        return Err("无法生成滚轮事件".into());
    }
    let wheel = Owned(wheel);
    CGEventSetLocation(wheel.0, at);
    // Chrome may ignore process-directed wheel events until the pointer is
    // inside the window. Move visibly using our tagged synthetic event.
    let pointer = CGEventCreateMouseEvent(NIL, 5, at, 0);
    if pointer.is_null() {
        return Err("无法生成鼠标移动事件".into());
    }
    let pointer = Owned(pointer);
    require_event_permission()?;
    cancel.mark_dispatched(lease)?;
    post_session(pid, &pointer, 0, Some(at))?;
    cancel.check()?;
    post_session(pid, &wheel, 0, Some(at))
}
unsafe fn mouse(
    pid: i32,
    kind: u32,
    at: NSPoint,
    button: u32,
    count: i64,
    cancel: &Cancel,
    lease: ActionLease,
) -> Result<(), String> {
    let ev = CGEventCreateMouseEvent(NIL, kind, at, button);
    if !ev.is_null() {
        CGEventSetIntegerValueField(ev, 1, count)
    }
    post(pid, ev, 0, cancel, lease)?;
    Ok(())
}

unsafe fn mouse_raw(pid: i32, kind: u32, at: NSPoint, button: u32, count: i64, cancel: &Cancel) -> Result<(), String> {
    let ev = CGEventCreateMouseEvent(NIL, kind, at, button);
    if !ev.is_null() {
        CGEventSetIntegerValueField(ev, 1, count)
    }
    post_raw(pid, ev, 0, cancel)
}

pub(super) struct TypeTarget {
    pub(super) window: Option<Owned>,
    window_frame: NSRect,
    pub(super) node: Owned,
    pub(super) before: String,
    pub(super) role: String,
    enabled: Option<bool>,
    pub(super) frame: NSRect,
    direct_write: bool,
    protected: bool,
    pub(super) identity: Option<controls::DraftFieldIdentity>,
    owned_identity: Option<controls::DraftFieldIdentity>,
    plan: controls::WritePlan,
}

fn allowed_write_plan(plan: controls::WritePlan) -> bool {
    matches!(
        plan,
        controls::WritePlan::NoOp
            | controls::WritePlan::DirectWrite
            | controls::WritePlan::ReadonlyPaste
            | controls::WritePlan::ReplaceOwnedDirect
            | controls::WritePlan::ReplaceOwnedPaste
    )
}

/// Capture every property that must still describe the same editable field
/// at the point a write is committed. The ownership decision is derived from
/// the same snapshot, so a resize, focus move, node replacement, value change,
/// or lost ledger entry cannot silently downgrade a write plan.
pub(super) unsafe fn capture_type_target(
    pid: i32,
    app: Obj,
    window: Option<&Owned>,
    window_frame: NSRect,
    text: &str,
    cancel: &Cancel,
) -> Result<TypeTarget, String> {
    cancel.check()?;
    let front = active();
    if front != pid && front != std::process::id() as i32 {
        return Err("目标应用已离开前台，未提交输入".into());
    }
    let current_window = controls::current_window(app).map_err(|_| "目标窗口无法核实，未提交输入".to_owned())?;
    let window_ok = match window {
        Some(expected) => {
            current_window
                .as_ref()
                .is_some_and(|current| CFEqual(current.0, expected.0))
                && frame_of(expected.0) == Some(window_frame)
        }
        None => current_window.is_none(),
    };
    if !window_ok {
        return Err("目标窗口或窗口位置已变化，未提交输入".into());
    }
    let node = controls::attr(app, "AXFocusedUIElement").ok_or("没有可核实的输入焦点，未提交输入")?;
    let role = string_value(node.0, "AXRole").unwrap_or_default();
    if !text_role(&role) {
        return Err("当前焦点不是普通文本编辑区，未提交输入".into());
    }
    let frame = frame_of(node.0).ok_or("无法核对文本框位置，未提交输入")?;
    let before = string_value(node.0, "AXValue").ok_or("无法核对文本框原值，未提交输入")?;
    let enabled = boolean(node.0, "AXEnabled");
    let protected = observe::protected(node.0);
    let direct_write = controls::ax_value_directly_writable(node.0);
    let identity = controls::draft_field_identity(pid, window, window_frame, &node, frame);
    let owned_identity = controls::owned_identity(identity.as_ref(), &before);
    let plan = controls::write_plan_for_owner(
        &role,
        enabled,
        protected,
        direct_write,
        Some(&before),
        text,
        owned_identity.is_some(),
    );
    if !allowed_write_plan(plan) {
        return Err(controls::write_plan_error(plan).into());
    }
    Ok(TypeTarget {
        window: window.map(|window| Owned(CFRetain(window.0))),
        window_frame,
        node,
        before,
        role,
        enabled,
        frame,
        direct_write,
        protected,
        identity,
        owned_identity,
        plan,
    })
}

pub(super) unsafe fn same_type_target(expected: &TypeTarget, current: &TypeTarget) -> bool {
    CFEqual(expected.node.0, current.node.0)
        && same_element(expected.window.as_ref(), current.window.as_ref())
        && expected.window_frame == current.window_frame
        && expected.role == current.role
        && expected.before == current.before
        && expected.enabled == current.enabled
        && expected.frame == current.frame
        && expected.direct_write == current.direct_write
        && expected.protected == current.protected
        && expected.identity == current.identity
        && expected.owned_identity == current.owned_identity
        && expected.plan == current.plan
}

pub(super) unsafe fn send(
    pid: i32,
    step: &Decision,
    size: NSSize,
    type_target: Option<&TypeTarget>,
    app: Obj,
    window: Option<&Owned>,
    window_frame: NSRect,
    cancel: &Cancel,
    lease: ActionLease,
) -> Result<bool, String> {
    use Decision::*;
    cancel.check()?;
    match step {
        Key { key } => {
            require_event_permission()?;
            let (code, flags) = chord(key).ok_or("未支持此快捷键")?;
            post(pid, CGEventCreateKeyboardEvent(NIL, code, true), flags, cancel, lease)?;
            post_raw(pid, CGEventCreateKeyboardEvent(NIL, code, false), flags, cancel)?;
            Ok(false)
        }
        Type { text } => {
            let baseline = type_target.ok_or("没有可核实的输入焦点，未提交输入")?;
            let current = capture_type_target(pid, app, window, window_frame, text, cancel)?;
            if !same_type_target(baseline, &current) {
                return Err("输入目标、字段内容或窗口在提交前已变化，未提交输入".into());
            }
            let node = current.node.0;
            let node_frame = current.frame;
            let before = current.before.as_str();
            let node_role = current.role.as_str();
            let key = ns("AXValue");
            match current.plan {
                controls::WritePlan::NoOp => return Ok(true),
                controls::WritePlan::ReadonlyPaste | controls::WritePlan::ReplaceOwnedPaste => {
                    let window = current
                        .window
                        .as_ref()
                        .or(window)
                        .ok_or("没有可核实的辅助功能窗口，未提交输入")?;
                    // Read-only Chromium/Electron editors accept a paste but
                    // ignore AXValue writes. Re-verify the unique target,
                    // focus it without claiming dispatch, then re-verify
                    // immediately before the one paste.
                    let focused = controls::focus_readonly_paste_target(
                        pid,
                        app,
                        window,
                        window_frame,
                        &current.node,
                        node_frame,
                        node_role,
                        before,
                        text,
                        current.owned_identity.as_ref(),
                        cancel,
                    )?;
                    if !controls::strict_readonly_paste_target(
                        pid,
                        app,
                        window,
                        window_frame,
                        &focused,
                        node_frame,
                        node_role,
                        before,
                        text,
                        current.owned_identity.as_ref(),
                        cancel,
                    )? {
                        return Err("粘贴前目标字段状态已变化，未提交输入".into());
                    }
                    replace_paste(pid, text, cancel, lease)?;
                    let readback = controls::verify_pasted_text(
                        pid,
                        app,
                        Some(window),
                        window_frame,
                        &focused,
                        &focused,
                        node_frame,
                        &before,
                        text,
                        cancel,
                    )?;
                    controls::record_owned_readback(pid, Some(window), window_frame, &readback);
                    return Ok(true);
                }
                controls::WritePlan::DirectWrite | controls::WritePlan::ReplaceOwnedDirect => {
                    cancel.mark_dispatched(lease)?;
                    let result = AXUIElementSetAttributeValue(
                        node,
                        Retained::as_ptr(&key) as Obj,
                        Retained::as_ptr(&ns(text)) as Obj,
                    );
                    if result != 0 {
                        return Err(format!(
                            "AXValue 写入返回错误 {result}；已停止，不会改用键盘重试，请核对字段"
                        ));
                    }
                    // AX accepted the change. Never append a second copy when
                    // readback is delayed, partial, or the application
                    // transforms text. Accept only an exact full readback.
                    let started_at = Instant::now();
                    let deadline = started_at + Duration::from_millis(controls::READBACK_DEADLINE_MS);
                    let mut schedule = controls::ReadbackSchedule::default();
                    let mut last_readback: Option<controls::TextReadback> = None;
                    loop {
                        cancel.check()?;
                        let actual = string_value(node, "AXValue").unwrap_or_default();
                        let state_changed = (active() != pid && active() != std::process::id() as i32)
                            || window.is_some_and(|window| {
                                current_window(app)
                                    .ok()
                                    .flatten()
                                    .is_none_or(|current| !CFEqual(current.0, window.0))
                                    || frame_of(window.0) != Some(window_frame)
                            })
                            || frame_of(node) != Some(node_frame)
                            || !same_element(Some(&current.node), attr(app, "AXFocusedUIElement").as_ref());
                        let allow_extra_line_breaks = string(node, "AXRole") == "AXTextArea";
                        let classified = classify_fill(text, &before, &actual, state_changed, allow_extra_line_breaks);
                        if classified.category == FillMismatch::Exact {
                            let readback =
                                controls::original_exact_readback(pid, app, window, window_frame, &current.node, text);
                            controls::record_owned_readback(pid, current.window.as_ref(), window_frame, &readback);
                            controls::record_text_readback("success", &readback);
                            return Ok(true);
                        }
                        let scan = schedule.decide(
                            classified.category,
                            before.is_empty(),
                            controls::readback_elapsed_ms(started_at),
                        );
                        if scan != controls::ReadbackScan::None {
                            let readback = controls::confirm_written_text(
                                pid,
                                app,
                                window,
                                window_frame,
                                &current.node,
                                node,
                                text,
                                cancel,
                            )?;
                            schedule.finish_scan(controls::readback_elapsed_ms(started_at));
                            if readback.confirmed {
                                controls::record_owned_readback(pid, current.window.as_ref(), window_frame, &readback);
                                controls::record_text_readback("success", &readback);
                                return Ok(true);
                            }
                            last_readback = Some(readback);
                        }
                        if Instant::now() >= deadline {
                            if !schedule.final_scan_done() {
                                let readback = controls::confirm_written_text(
                                    pid,
                                    app,
                                    window,
                                    window_frame,
                                    &current.node,
                                    node,
                                    text,
                                    cancel,
                                )?;
                                schedule.finish_scan(controls::READBACK_DEADLINE_MS);
                                if readback.confirmed {
                                    controls::record_owned_readback(
                                        pid,
                                        current.window.as_ref(),
                                        window_frame,
                                        &readback,
                                    );
                                    controls::record_text_readback("success", &readback);
                                    return Ok(true);
                                }
                                last_readback = Some(readback);
                            }
                            if let Some(readback) = &last_readback {
                                controls::record_text_readback("final", readback);
                            }
                            return Err(format_fill_error(classified, text));
                        }
                        let pause = Duration::from_millis(30).min(deadline.saturating_duration_since(Instant::now()));
                        if !pause.is_zero() {
                            std::thread::sleep(pause);
                        }
                    }
                }
                _ => return Err(controls::write_plan_error(current.plan).into()),
            }
        }
        _ => {
            require_event_permission()?;
            let at = step.target(size)?.ok_or("缺少操作位置")?;
            match step {
                Scroll { lines, .. } => scroll_session(pid, at, *lines, cancel, lease).map(|()| false),
                Drag { to_x, to_y, .. } => {
                    let end = point(size, *to_x, *to_y)?;
                    mouse(pid, 1, at, 0, 1, cancel, lease)?;
                    let mut last = at;
                    let moved = (|| {
                        for i in 1..=18 {
                            cancel.check()?;
                            let t = i as f64 / 18.;
                            last = NSPoint::new(at.x + (end.x - at.x) * t, at.y + (end.y - at.y) * t);
                            mouse_raw(pid, 6, last, 0, 1, cancel)?;
                            std::thread::sleep(Duration::from_millis(12));
                        }
                        Ok(())
                    })();
                    let released = mouse_raw(pid, 2, last, 0, 1, cancel);
                    moved.and(released).map(|()| false)
                }
                Click { .. } | Double { .. } | Right { .. } => {
                    let right = matches!(step, Right { .. }) as u32;
                    for count in 1..=if matches!(step, Double { .. }) { 2 } else { 1 } {
                        cancel.check()?;
                        mouse(pid, 1 + right * 2, at, right, count, cancel, lease)?;
                        mouse_raw(pid, 2 + right * 2, at, right, count, cancel)?;
                    }
                    Ok(false)
                }
                _ => Err("不可执行的动作".into()),
            }
        }
    }
}

pub(super) fn require_event_permission() -> Result<(), String> {
    if unsafe { CGPreflightPostEventAccess() } {
        Ok(())
    } else {
        Err("[BLOCKED_PERMISSION_AX] 请在电脑权限中允许辅助功能控制".into())
    }
}

// Replace the focused field's contents: save every clipboard representation,
// put the literal text on the general pasteboard, send Cmd+A then Cmd+V, and
// restore the clipboard. Event permission is checked before the clipboard is
// touched so a denied fallback cannot disturb user data.
pub(in crate::native::controls) unsafe fn replace_paste(
    pid: i32,
    text: &str,
    cancel: &Cancel,
    lease: ActionLease,
) -> Result<(), String> {
    if !CGPreflightPostEventAccess() {
        return Err("[BLOCKED_PERMISSION_AX] 请在电脑权限中允许辅助功能控制，未改动剪贴板".into());
    }
    let pb: Obj = msg_send![class!(NSPasteboard), generalPasteboard];
    let mut clipboard = clipboard::Lease::acquire(pb)?;
    cancel.check()?;
    clipboard.put(text)?;
    let command = 1 << 20;
    let result = (|| {
        for (index, code) in REPLACE_PASTE_KEYS.into_iter().enumerate() {
            cancel.check()?;
            if index == 0 {
                post(pid, CGEventCreateKeyboardEvent(NIL, code, true), command, cancel, lease)?;
            } else {
                post_raw(pid, CGEventCreateKeyboardEvent(NIL, code, true), command, cancel)?;
            }
            post_raw(pid, CGEventCreateKeyboardEvent(NIL, code, false), command, cancel)?;
            std::thread::sleep(Duration::from_millis(35));
        }
        std::thread::sleep(Duration::from_millis(220));
        cancel.check()
    })();
    let restored = clipboard.restore();
    result.and(restored)
}
