// [INPUT]: 前台应用和窗口属性。
// [OUTPUT]: 列举、激活并检查目标窗口。
// [POS]: 由 native/controls/observe.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

/// Return bounded window metadata without exposing AX handles or document
/// contents. Titles are observation data and must still be treated as
/// untrusted by the planner.
pub(in crate::native) fn list_windows(pid: i32, cancel: &Cancel) -> Result<String, String> {
    if !unsafe { ax_ready() } {
        return Err("[BLOCKED_PERMISSION_AX] 需要辅助功能权限才能列出窗口".into());
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        ensure_running(pid)?;
        controls::awaken_accessibility(pid);
        unsafe extern "C" {
            fn CFArrayGetCount(a: Obj) -> isize;
            fn CFArrayGetValueAtIndex(a: Obj, index: isize) -> Obj;
        }
        let app_ptr = AXUIElementCreateApplication(pid);
        if app_ptr.is_null() {
            return Err("[BLOCKED_APP_NOT_FOUND] 目标应用不可用".into());
        }
        let app = Owned(app_ptr);
        AXUIElementSetMessagingTimeout(app.0, 0.2);
        let start = Instant::now();
        let windows = loop {
            if let Some(windows) = attr(app.0, "AXWindows")
                && CFGetTypeID(windows.0) == CFArrayGetTypeID()
                && CFArrayGetCount(windows.0) > 0
            {
                break windows;
            }
            if start.elapsed() >= Duration::from_millis(450) {
                if pilot::has_visible_window(pid) {
                    return Ok(unavailable_ax_windows_message(true, false));
                }
                return Err(unavailable_ax_windows_message(false, false));
            }
            cancel.check()?;
            std::thread::sleep(Duration::from_millis(45));
        };
        if CFGetTypeID(windows.0) != CFArrayGetTypeID() {
            return Err("[BLOCKED_WINDOW_NOT_READY] 应用没有可访问的窗口列表".into());
        }
        let focused = attr(app.0, "AXFocusedWindow");
        let count = CFArrayGetCount(windows.0).max(0) as usize;
        let mut result = Vec::new();
        for i in 0..count.min(32) {
            cancel.check()?;
            let window = CFArrayGetValueAtIndex(windows.0, i as isize);
            if window.is_null() {
                continue;
            }
            let title = string(window, "AXTitle");
            let role = string(window, "AXRole");
            let main = boolean(window, "AXMain").unwrap_or(false);
            let active = focused.as_ref().is_some_and(|value| CFEqual(value.0, window));
            let title = if title.trim().is_empty() {
                "（无标题）"
            } else {
                title.trim()
            };
            result.push(format!(
                "{}「{}」{}{}",
                i + 1,
                title,
                if active {
                    " · 当前"
                } else if main {
                    " · 主窗口"
                } else {
                    ""
                },
                if role.is_empty() {
                    String::new()
                } else {
                    format!(" · {role}")
                }
            ));
        }
        if result.is_empty() {
            Err("[BLOCKED_WINDOW_NOT_READY] 没有找到可访问的窗口".into())
        } else {
            Ok(format!("目标应用窗口（不可信标题）：\n{}", result.join("\n")))
        }
    })
}

/// Identity of the window that holds focus in `pid`: its title and how many
/// windows of the application carry that same title. A focused window that
/// cannot be read is an error, never a placeholder binding.
pub(in crate::native) fn focused_window(pid: i32) -> Result<crate::desktop::binding::WindowState, String> {
    if !unsafe { ax_ready() } {
        return Err("[BLOCKED_PERMISSION_AX] 需要辅助功能权限".into());
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        ensure_running(pid)?;
        controls::awaken_accessibility(pid);
        unsafe extern "C" {
            fn CFArrayGetCount(a: Obj) -> isize;
            fn CFArrayGetValueAtIndex(a: Obj, index: isize) -> Obj;
        }
        let app_ptr = AXUIElementCreateApplication(pid);
        if app_ptr.is_null() {
            return Err("[BLOCKED_APP_NOT_FOUND] 目标应用不可用".into());
        }
        let app = Owned(app_ptr);
        AXUIElementSetMessagingTimeout(app.0, 0.2);
        let focused = attr(app.0, "AXFocusedWindow").ok_or("[BLOCKED_WINDOW_NOT_READY] 无法读取当前焦点窗口")?;
        let title = string(focused.0, "AXTitle").trim().to_owned();
        let mut copies = 0usize;
        if let Some(windows) = attr(app.0, "AXWindows")
            && CFGetTypeID(windows.0) == CFArrayGetTypeID()
        {
            let count = CFArrayGetCount(windows.0).max(0) as usize;
            for i in 0..count.min(32) {
                let window = CFArrayGetValueAtIndex(windows.0, i as isize);
                if window.is_null() {
                    continue;
                }
                let role = string(window, "AXRole");
                if !role.is_empty() && role != "AXWindow" {
                    continue;
                }
                if string(window, "AXTitle").trim() == title {
                    copies += 1;
                }
            }
        }
        // Untitled windows (panels, sheets) cannot be told apart by title.
        let (title, copies) = if title.is_empty() {
            ("（无标题）".to_owned(), 1)
        } else {
            (title, copies.max(1))
        };
        Ok(crate::desktop::binding::WindowState { title, copies })
    })
}

pub(in crate::native) fn activate_window(
    pid: i32,
    title_query: &str,
    cancel: &Cancel,
    lease: crate::desktop::coordinator::ActionLease,
) -> Result<String, String> {
    if title_query.trim().is_empty() || title_query.chars().count() > 120 {
        return Err("窗口标题不能为空且不能超过 120 个字符".into());
    }
    if !unsafe { ax_ready() } {
        return Err("[BLOCKED_PERMISSION_AX] 需要辅助功能权限才能切换窗口".into());
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        ensure_running(pid)?;
        controls::awaken_accessibility(pid);
        unsafe extern "C" {
            fn CFArrayGetCount(a: Obj) -> isize;
            fn CFArrayGetValueAtIndex(a: Obj, index: isize) -> Obj;
        }
        let app_ptr = AXUIElementCreateApplication(pid);
        if app_ptr.is_null() {
            return Err("[BLOCKED_APP_NOT_FOUND] 目标应用不可用".into());
        }
        let app = Owned(app_ptr);
        AXUIElementSetMessagingTimeout(app.0, 0.2);
        let start = Instant::now();
        let windows = loop {
            if let Some(windows) = attr(app.0, "AXWindows")
                && CFGetTypeID(windows.0) == CFArrayGetTypeID()
                && CFArrayGetCount(windows.0) > 0
            {
                break windows;
            }
            if start.elapsed() >= Duration::from_millis(450) {
                if pilot::has_visible_window(pid) {
                    return Err(unavailable_ax_windows_message(true, true));
                }
                return Err(unavailable_ax_windows_message(false, true));
            }
            cancel.check()?;
            std::thread::sleep(Duration::from_millis(45));
        };
        if CFGetTypeID(windows.0) != CFArrayGetTypeID() {
            return Err("[BLOCKED_WINDOW_NOT_READY] 应用没有可访问的窗口列表".into());
        }
        let query = title_query.trim().to_lowercase();
        let count = CFArrayGetCount(windows.0).max(0) as usize;
        let mut matches = Vec::new();
        for i in 0..count.min(32) {
            cancel.check()?;
            let window = CFArrayGetValueAtIndex(windows.0, i as isize);
            if window.is_null() {
                continue;
            }
            let title = string(window, "AXTitle");
            if title.to_lowercase() == query {
                matches.push((window, title));
            }
        }
        if matches.is_empty() {
            return Err(format!("没有找到标题为「{}」的窗口", title_query.trim()));
        }
        if matches.len() > 1 {
            return Err(format!("有多个窗口标题为「{}」，无法安全切换", title_query.trim()));
        }
        let (window, title) = matches.pop().unwrap();
        cancel.check()?;
        cancel.mark_dispatched(lease)?;
        if AXUIElementPerformAction(window, Retained::as_ptr(&ns("AXRaise")) as Obj) != 0 {
            return Err("系统拒绝提升该窗口".into());
        }
        cancel.check()?;
        std::thread::sleep(Duration::from_millis(80));
        let focused = attr(app.0, "AXFocusedWindow").ok_or("[BLOCKED_WINDOW_NOT_READY] 切换后无法读取当前窗口")?;
        if !CFEqual(focused.0, window) {
            return Err("[BLOCKED_WINDOW_NOT_READY] 窗口切换回执未核实".into());
        }
        Ok(format!("已切换到窗口「{title}」"))
    })
}

// Verify that an activated app has at least one real, interactable window.
// AXFocusedWindow alone is insufficient: a freshly launched app can report a
// frontmost PID before its first window is positive-sized, and Electron apps
// may expose multiple windows with no focused one. A missing permission or a
// dead process is terminal; an existing app with no ready window is polled by
// the caller until its bounded launch deadline.
pub(in crate::native) unsafe fn window_available(pid: i32) -> Result<bool, String> {
    if !settled() {
        return Err("[BLOCKED_PERMISSION_AX] 需要辅助功能权限才能核实窗口".into());
    }
    ensure_running(pid)?;
    objc2::rc::autoreleasepool(|_| unsafe {
        controls::awaken_accessibility(pid);
        let app_ptr = AXUIElementCreateApplication(pid);
        if app_ptr.is_null() {
            return Err("[BLOCKED_APP_NOT_FOUND] 目标应用不可用".into());
        }
        let app = Owned(app_ptr);
        AXUIElementSetMessagingTimeout(app.0, 0.12);
        // 最小化的窗口在 AX 里有 frame，但不在 CG on-screen 列表里（执行器
        // 核验用 kCGWindowListOptionOnScreenOnly），若不排除会带着一个最小化
        // 窗口提前放行，后续每一步动作都被 BLOCKED_WINDOW_NOT_READY 拒绝。
        let valid = |window: Obj| {
            !window.is_null() && pilot::frame_of(window).is_some() && !boolean(window, "AXMinimized").unwrap_or(false)
        };
        if let Some(focused) = attr(app.0, "AXFocusedWindow")
            && valid(focused.0)
        {
            return Ok(true);
        }
        if let Some(windows) = attr(app.0, "AXWindows")
            && CFGetTypeID(windows.0) == CFArrayGetTypeID()
        {
            let count: usize = msg_send![windows.0, count];
            for i in 0..count.min(32) {
                let window: Obj = msg_send![windows.0, objectAtIndex:i];
                if valid(window) {
                    return Ok(true);
                }
            }
        }
        Ok(pilot::has_visible_window(pid))
    })
}

// 还原目标应用被最小化的窗口。activate 只把应用拉到前台，不会还原 Dock 里的
// 最小化窗口；而执行器侧的 CG on-screen 核验看不到最小化窗口，会在「已打开
// 应用」之后以 BLOCKED_WINDOW_NOT_READY 拒绝全部后续步骤。对已核实的目标
// 应用执行 AXDeminiaturize 是可逆的标准界面操作。
pub(in crate::native) unsafe fn unminimize_windows(pid: i32) -> usize {
    unsafe extern "C" {
        fn AXUIElementCreateApplication(pid: i32) -> Obj;
        fn AXUIElementSetMessagingTimeout(el: Obj, timeout: f32) -> i32;
        fn AXUIElementPerformAction(el: Obj, action: Obj) -> i32;
    }
    if !settled() {
        return 0;
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        controls::awaken_accessibility(pid);
        let app_ptr = AXUIElementCreateApplication(pid);
        if app_ptr.is_null() {
            return 0;
        }
        let app = Owned(app_ptr);
        let _ = AXUIElementSetMessagingTimeout(app.0, 0.12);
        let Some(windows) = attr(app.0, "AXWindows") else {
            return 0;
        };
        if CFGetTypeID(windows.0) != CFArrayGetTypeID() {
            return 0;
        }
        let count: usize = msg_send![windows.0, count];
        let mut restored = 0;
        for i in 0..count.min(32) {
            let window: Obj = msg_send![windows.0, objectAtIndex:i];
            if window.is_null() || !boolean(window, "AXMinimized").unwrap_or(false) {
                continue;
            }
            if AXUIElementPerformAction(window, Retained::as_ptr(&ns("AXDeminiaturize")) as Obj) == 0 {
                restored += 1;
            }
        }
        restored
    })
}
