// [INPUT]: AX窗口和图层几何。
// [OUTPUT]: 核实窗口归属与坐标命中。
// [POS]: 由 native/controls/pilot.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

pub(in crate::native::controls) unsafe fn target(pid: i32) -> Result<(Owned, Owned), String> {
    let app = validated_app(pid)?;
    let win = current_window(app.0)?.ok_or("[BLOCKED_WINDOW_NOT_READY] 目标应用没有可操作的窗口")?;
    if let Some(field) = attr(app.0, "AXFocusedUIElement")
        && (string(field.0, "AXSubrole") == "AXSecureTextField" || boolean(field.0, "AXProtectedContent") == Some(true))
    {
        return Err("当前为受保护字段，已暂停看屏操作".into());
    }
    Ok((app, win))
}

unsafe fn validated_app(pid: i32) -> Result<Owned, String> {
    let front = active();
    if pid <= 0 || pid == std::process::id() as i32 {
        return Err("[BLOCKED_WINDOW_NOT_READY] 当前没有可操作的目标应用".into());
    }
    if front != pid && front != std::process::id() as i32 {
        let timing = crate::diagnostics::performance::Span::new("foreground_check");
        timing.record("blocked", foreground_diagnostics(pid));
        return Err("[BLOCKED_WINDOW_NOT_READY] 原目标已离开前台".into());
    }
    let app: Obj = msg_send![class!(NSRunningApplication),runningApplicationWithProcessIdentifier:pid];
    if app.is_null() {
        return Err("[BLOCKED_APP_NOT_FOUND] 目标应用已退出".into());
    }
    let terminated: Bool = msg_send![app, isTerminated];
    if terminated.as_bool() {
        return Err("[BLOCKED_APP_NOT_FOUND] 目标应用已退出".into());
    }
    let id: *const NSString = msg_send![app, bundleIdentifier];
    if !id.is_null()
        && matches!(
            (*id).to_string().as_str(),
            "com.apple.systempreferences"
                | "com.apple.SecurityAgent"
                | "com.apple.Terminal"
                | "com.googlecode.iterm2"
                | "com.apple.keychainaccess"
        )
    {
        return Err("系统授权、密钥管理和终端请由本人操作".into());
    }
    let p = AXUIElementCreateApplication(pid);
    if p.is_null() {
        return Err("[BLOCKED_APP_NOT_FOUND] 目标应用不可用".into());
    }
    let app = Owned(p);
    AXUIElementSetMessagingTimeout(p, 0.2);
    Ok(app)
}

pub(in crate::native) fn verify_target(pid: i32) -> Result<(), String> {
    unsafe { resolved_target(pid).map(|_| ()) }
}
// AX frame of a window element in top-left screen coordinates.
pub(in crate::native::controls) unsafe fn frame_of(window: Obj) -> Option<NSRect> {
    let p = attr(window, "AXPosition")?;
    let s = attr(window, "AXSize")?;
    let mut f = NSRect::default();
    if CFGetTypeID(p.0) != AXValueGetTypeID()
        || CFGetTypeID(s.0) != AXValueGetTypeID()
        || !AXValueGetValue(p.0, 1, (&mut f.origin as *mut NSPoint).cast())
        || !AXValueGetValue(s.0, 2, (&mut f.size as *mut NSSize).cast())
        || f.size.width <= 0.
        || f.size.height <= 0.
    {
        return None;
    }
    Some(f)
}
unsafe fn ax_hit(app: Obj, at: NSPoint) -> Option<Owned> {
    let mut node = NIL;
    if AXUIElementCopyElementAtPosition(app, at.x as f32, at.y as f32, &mut node) != 0 || node.is_null() {
        return None;
    }
    Some(Owned(node))
}
pub(super) const MIN_CG_WINDOW_SIDE: f64 = 80.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::native) struct CgWindow {
    pub(super) id: i64,
    pub frame: NSRect,
}

pub(super) fn same_window_geometry(
    expected: CgWindow,
    frame: NSRect,
    current: CgWindow,
    current_frame: NSRect,
    has_ax_window: bool,
) -> bool {
    // Chrome can report different compositor bounds for the same window
    // while its AX window and geometry remain unchanged. The AX path anchors
    // crops and actions to that exact window and frame. For CG-only targets
    // there is no independent geometry, so the CG frame must also match.
    expected.id == current.id && frame == current_frame && (has_ax_window || expected.frame == current.frame)
}

pub(super) fn strict_cg_window(pid_i32: i32, layer: isize, alpha: f64, id: i64, frame: NSRect) -> Option<CgWindow> {
    let valid_frame = frame.origin.x.is_finite()
        && frame.origin.y.is_finite()
        && frame.size.width.is_finite()
        && frame.size.height.is_finite()
        && frame.size.width >= MIN_CG_WINDOW_SIDE
        && frame.size.height >= MIN_CG_WINDOW_SIDE;
    (pid_i32 > 0 && layer == 0 && alpha.is_finite() && alpha > 0. && id > 0 && valid_frame)
        .then_some(CgWindow { id, frame })
}

pub(super) fn choose_cg_window<'a>(
    mut windows: impl Iterator<Item = (i32, isize, f64, i64, NSRect)>,
) -> Option<CgWindow> {
    let mut best: Option<CgWindow> = None;
    for (pid, layer, alpha, id, frame) in windows.by_ref() {
        let Some(candidate) = strict_cg_window(pid, layer, alpha, id, frame) else {
            continue;
        };
        if best.is_none_or(|current| {
            candidate.frame.size.width * candidate.frame.size.height
                > current.frame.size.width * current.frame.size.height
        }) {
            best = Some(candidate);
        }
    }
    best
}

// CG window bounds are independent of the AX tree, so they stay reliable for
// Catalyst and custom-drawn apps whose AX hit-testing or window geometry is
// broken or partial. Top-left origin, same space the planner's points use.
// Only opaque normal-layer surfaces are accepted: utility/overlay windows are
// not evidence that the app owns a usable document window.
pub(super) unsafe fn on_screen_windows() -> Vec<(i32, isize, f64, i64, NSRect)> {
    unsafe extern "C" {
        fn CGWindowListCopyWindowInfo(option: u32, relativeTo: u32) -> Obj;
        static kCGWindowOwnerPID: Obj;
        static kCGWindowLayer: Obj;
        static kCGWindowBounds: Obj;
        static kCGWindowNumber: Obj;
        static kCGWindowAlpha: Obj;
    }
    let list = CGWindowListCopyWindowInfo(1, 0);
    if list.is_null() {
        return Vec::new();
    }
    let list = Owned(list);
    let count: usize = msg_send![list.0, count];
    let mut windows = Vec::new();
    for i in 0..count {
        let item: Obj = msg_send![list.0, objectAtIndex:i];
        let owner: Obj = msg_send![item, objectForKey:kCGWindowOwnerPID];
        if owner.is_null() {
            continue;
        }
        let pid: i32 = msg_send![owner, intValue];
        let layer: Obj = msg_send![item, objectForKey:kCGWindowLayer];
        let layer: isize = if layer.is_null() {
            0
        } else {
            msg_send![layer, integerValue]
        };
        let id: Obj = msg_send![item, objectForKey:kCGWindowNumber];
        let id: i64 = if id.is_null() { 0 } else { msg_send![id, longLongValue] };
        let alpha: Obj = msg_send![item, objectForKey:kCGWindowAlpha];
        let alpha: f64 = if alpha.is_null() {
            0.
        } else {
            msg_send![alpha, doubleValue]
        };
        let bounds: Obj = msg_send![item, objectForKey:kCGWindowBounds];
        if bounds.is_null() {
            continue;
        }
        let edge = |key: &str| -> f64 {
            let k = ns(key);
            let v: Obj = msg_send![bounds, objectForKey:Retained::as_ptr(&k)];
            if v.is_null() { 0. } else { msg_send![v, doubleValue] }
        };
        let (x, y, w, h) = (edge("X"), edge("Y"), edge("Width"), edge("Height"));
        let frame = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        windows.push((pid, layer, alpha, id, frame));
    }
    windows
}

unsafe fn cg_window(pid: i32) -> Option<CgWindow> {
    choose_cg_window(on_screen_windows().into_iter().filter(|(owner, ..)| *owner == pid))
}

pub(in crate::native) fn tracking_window(pid: i32) -> Option<CgWindow> {
    objc2::rc::autoreleasepool(|_| unsafe {
        if active() != pid {
            return None;
        }
        on_screen_windows()
            .into_iter()
            .find_map(|(owner, layer, alpha, id, frame)| {
                (owner == pid)
                    .then(|| strict_cg_window(owner, layer, alpha, id, frame))
                    .flatten()
            })
    })
}

pub(in crate::native) unsafe fn has_visible_window(pid: i32) -> bool {
    cg_window(pid).is_some()
}

pub(in crate::native) struct ResolvedWindow {
    pub(super) app: Owned,
    pub(super) ax_window: Option<Owned>,
    pub(in crate::native) frame: NSRect,
    pub(in crate::native) cg: CgWindow,
}

#[derive(Clone)]
pub(in crate::native) struct TargetIdentity {
    pub(super) pid: i32,
    pub(super) ax_window: Option<Owned>,
    pub(super) cg: CgWindow,
    pub(super) frame: NSRect,
}

impl TargetIdentity {
    pub(super) fn matches(&self, pid: i32, current: &ResolvedWindow) -> bool {
        self.pid > 0
            && self.pid == pid
            && same_window_geometry(self.cg, self.frame, current.cg, current.frame, self.ax_window.is_some())
            && unsafe { same_element(self.ax_window.as_ref(), current.ax_window.as_ref()) }
    }
}

impl ResolvedWindow {
    pub(super) fn identity(&self, pid: i32) -> TargetIdentity {
        TargetIdentity {
            pid,
            ax_window: self
                .ax_window
                .as_ref()
                .map(|window| Owned(unsafe { CFRetain(window.0) })),
            cg: self.cg,
            frame: self.frame,
        }
    }
}

pub(in crate::native) const NO_VISIBLE_WINDOW: &str = "[BLOCKED_WINDOW_NOT_READY] 目标应用没有已核实的可见普通窗口";

pub(super) unsafe fn resolved_target(pid: i32) -> Result<ResolvedWindow, String> {
    let app = validated_app(pid)?;
    let ax_window = current_window(app.0)?;
    let mut cg = cg_window(pid);
    if cg.is_none() && ax_window.is_some() {
        // AX 报告有窗口而 CG on-screen 列表看不到：典型是窗口被最小化（activate
        // 不会还原它），或刚发生空间切换、合成器尚未把它列入 on-screen。先还原
        // 最小化窗口，再做有界重试；直接报错会让本步及其重试全部被拒。
        observe::unminimize_windows(pid);
        for attempt in 0..5 {
            std::thread::sleep(Duration::from_millis(if attempt == 0 { 80 } else { 120 }));
            if let Some(found) = cg_window(pid) {
                cg = Some(found);
                break;
            }
        }
    }
    let cg = cg.ok_or(NO_VISIBLE_WINDOW)?;
    let frame = ax_window
        .as_ref()
        .and_then(|window| frame_of(window.0))
        .unwrap_or(cg.frame);
    Ok(ResolvedWindow {
        app,
        ax_window,
        frame,
        cg,
    })
}
// Menu bar height in points (top strip of the main screen, CG top-left
// coordinates match the planner's points).
unsafe fn menu_bar_height() -> f64 {
    let main: Obj = msg_send![class!(NSScreen), mainScreen];
    if main.is_null() {
        return 0.;
    }
    let frame: NSRect = msg_send![main, frame];
    let visible: NSRect = msg_send![main, visibleFrame];
    (frame.size.height - visible.size.height).max(0.)
}
pub(super) unsafe fn frontmost(pid: i32) -> bool {
    let active = active();
    active == pid || active == std::process::id() as i32
}
// Use system-wide hit-testing for global input. An onscreen window list can
// contain transparent desktop-wide Dock surfaces that do not receive input.
// Fall back to the front-to-back on-screen CGWindow list when a custom app
// has no useful AX hit-test, while refusing our own overlay surface.
pub(super) unsafe fn visible_owner(at: NSPoint) -> Option<i32> {
    unsafe extern "C" {
        fn AXUIElementCreateSystemWide() -> Obj;
        fn AXUIElementGetPid(element: Obj, pid: *mut i32) -> i32;
    }
    let raw = AXUIElementCreateSystemWide();
    if !raw.is_null() {
        let system = Owned(raw);
        if let Some(element) = ax_hit(system.0, at) {
            let mut pid = 0;
            if AXUIElementGetPid(element.0, &mut pid) == 0 && pid > 0 && pid != std::process::id() as i32 {
                return Some(pid);
            }
        }
    }
    on_screen_windows()
        .into_iter()
        .find_map(|(pid, layer, alpha, id, frame)| {
            (pid != std::process::id() as i32
                && point_inside(frame, at)
                && strict_cg_window(pid, layer, alpha, id, frame).is_some())
            .then_some(pid)
        })
}

pub(super) fn point_inside(frame: NSRect, point: NSPoint) -> bool {
    point.x >= frame.origin.x
        && point.x < frame.origin.x + frame.size.width
        && point.y >= frame.origin.y
        && point.y < frame.origin.y + frame.size.height
}
// A scrolling document changes the leaf underneath the cursor. Preserve
// the identity of its scrollable container across confirmation instead.
pub(super) unsafe fn scroll_container(node: &Owned, cancel: &Cancel) -> Result<Option<Owned>, String> {
    let mut current = Owned(CFRetain(node.0));
    for _ in 0..12 {
        cancel.check()?;
        if matches!(
            string(current.0, "AXRole").as_str(),
            "AXScrollArea" | "AXWebArea" | "AXList" | "AXTable" | "AXOutline"
        ) {
            return Ok(Some(current));
        }
        let Some(parent) = attr(current.0, "AXParent") else {
            break;
        };
        if CFEqual(current.0, parent.0) {
            break;
        }
        current = parent;
    }
    Ok(None)
}
pub(super) unsafe fn hit(app: Obj, window: Obj, at: NSPoint, pid: i32) -> Result<Owned, String> {
    let ax_geometry = frame_of(window);
    let mut verified = None;
    if let Some(node) = ax_hit(app, at) {
        let inside = CFEqual(window, node.0) || attr(node.0, "AXWindow").is_some_and(|w| CFEqual(w.0, window));
        if !inside && attr(node.0, "AXWindow").is_some() {
            return Err("命中其他窗口，已取消操作".into());
        }
        if inside {
            if string(node.0, "AXSubrole") == "AXSecureTextField" || boolean(node.0, "AXProtectedContent") == Some(true)
            {
                return Err("不能操作受保护字段".into());
            }
            return Ok(node);
        }
        // An element without a usable AXWindow back-reference cannot confirm
        // or refute the target; keep it as a last-resort answer below.
        verified = Some(node);
    }
    let inside = |f: NSRect| {
        at.x >= f.origin.x
            && at.x <= f.origin.x + f.size.width
            && at.y >= f.origin.y
            && at.y <= f.origin.y + f.size.height
    };
    // The menu bar lives above every window and is owned by WindowServer,
    // but its menus belong to the frontmost app — planner clicks on menu
    // bar items (显示 → 科学) are legitimate targets.
    if at.y <= unsafe { menu_bar_height() } && unsafe { frontmost(pid) } {
        return Ok(verified.unwrap_or_else(|| Owned(CFRetain(window))));
    }
    // Custom-drawn apps expose no inner AX elements, so AX hit-testing cannot
    // confirm the target. Accept points that fall inside the foreground
    // window's own frame instead; events are posted to that app only.
    if let Some(f) = ax_geometry
        && inside(f)
    {
        return Ok(verified.unwrap_or_else(|| Owned(CFRetain(window))));
    }
    if let Some(f) = unsafe { cg_window(pid).map(|w| w.frame) }
        && inside(f)
    {
        return Ok(verified.unwrap_or_else(|| Owned(CFRetain(window))));
    }
    let geometry = ax_geometry.map_or_else(
        || "AX 无窗口几何".to_string(),
        |f| {
            format!(
                "AX 窗口 ({:.0},{:.0}) {}×{}",
                f.origin.x, f.origin.y, f.size.width, f.size.height
            )
        },
    );
    Err(format!(
        "无法核实该位置属于目标应用（落点 {:.0},{:.0} · {geometry}）",
        at.x, at.y
    ))
}

pub(in crate::native) unsafe fn hit_resolved(
    resolved: &ResolvedWindow,
    at: NSPoint,
    pid: i32,
) -> Result<Owned, String> {
    let inside = at.x >= resolved.cg.frame.origin.x
        && at.x <= resolved.cg.frame.origin.x + resolved.cg.frame.size.width
        && at.y >= resolved.cg.frame.origin.y
        && at.y <= resolved.cg.frame.origin.y + resolved.cg.frame.size.height;
    if !inside {
        return Err(format!("无法核实该位置属于目标应用（落点 {:.0},{:.0}）", at.x, at.y));
    }
    if !frontmost(pid) {
        return Err("目标应用已离开前台".into());
    }
    if visible_owner(at) != Some(pid) {
        return Err("目标位置被其他窗口遮挡或无法核实归属".into());
    }
    Ok(Owned(CFRetain(resolved.app.0)))
}
