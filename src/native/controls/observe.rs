// AX objects stay on this task's worker. The planner gets bounded control
// metadata, never editable values, static document text or native handles.
use super::*;
use serde_json::json;
use std::collections::VecDeque;

pub(in crate::native) struct View {
    pid: i32,
    window: Owned,
    focus: Option<Owned>,
    selection: Option<[isize; 2]>,
    pub(in crate::native) summary: String,
    // True when the scan barely visited anything — the lazy-AX signature of
    // a Chromium/Electron app that has not built its accessibility tree yet.
    pub(in crate::native) sparse: bool,
}

impl View {
    // Local comparison only. Never serialize or return the field contents.
    pub(in crate::native) fn matches_text(&self, text: &str) -> bool {
        self.focus.as_ref().is_some_and(|field| unsafe {
            text_role(&string(field.0, "AXRole"))
                && !protected(field.0)
                && string_value(field.0, "AXValue").as_deref() == Some(text)
        })
    }
    pub(in crate::native) fn still_current(
        &self,
        pid: i32,
        keyboard: bool,
    ) -> Result<bool, String> {
        if self.pid != pid {
            return Ok(false);
        }
        objc2::rc::autoreleasepool(|_| unsafe {
            let (app, window) = pilot::target(pid)?;
            Ok(CFEqual(self.window.0, window.0)
                && (!keyboard
                    || same_element(
                        self.focus.as_ref(),
                        attr(app.0, "AXFocusedUIElement").as_ref(),
                    )))
        })
    }
}

fn role_name(role: &str) -> Option<&'static str> {
    Some(match role {
        "AXButton" => "按钮",
        "AXPopUpButton" => "弹出按钮",
        "AXRadioButton" => "单选",
        "AXCheckBox" => "复选",
        "AXLink" => "链接",
        "AXTextField" => "文本框",
        "AXSearchField" => "搜索框",
        "AXTextArea" => "编辑区",
        "AXMenuItem" => "菜单项",
        _ => return None,
    })
}
unsafe fn protected(node: Obj) -> bool {
    string(node, "AXSubrole") == "AXSecureTextField"
        || boolean(node, "AXProtectedContent") == Some(true)
}

unsafe fn scan(pid: i32, cancel: &Cancel) -> Result<View, String> {
    let (app, window) = pilot::target(pid)?;
    AXUIElementSetMessagingTimeout(app.0, 0.06);
    let focus = attr(app.0, "AXFocusedUIElement");
    let role = string(window.0, "AXRole");
    let modal = role == "AXSheet"
        || boolean(window.0, "AXModal") == Some(true)
        || matches!(
            string(window.0, "AXSubrole").as_str(),
            "AXDialog" | "AXSystemDialog"
        );
    let mut queue = VecDeque::from([Owned(CFRetain(window.0))]);
    let mut controls = Vec::new();
    let start = Instant::now();
    let mut visited = 0;
    let mut partial = false;
    while let Some(node) = queue.pop_front() {
        cancel.check()?;
        visited += 1;
        if visited > 180 || controls.len() >= 28 || start.elapsed() > Duration::from_millis(320) {
            partial = true;
            break;
        }
        let role = string(node.0, "AXRole");
        if protected(node.0) {
            continue;
        }
        if let Some(kind) = role_name(&role) {
            let label = ["AXTitle", "AXDescription", "AXPlaceholderValue", "AXHelp"]
                .into_iter()
                .find_map(|key| {
                    string_value(node.0, key).filter(|v| {
                        !v.trim().is_empty()
                            && v.chars().count() <= 64
                            && !v.chars().any(char::is_control)
                    })
                });
            let mut item = json!({"类型":kind,"名称":label.as_deref().map(str::trim)});
            if boolean(node.0, "AXEnabled") == Some(false) {
                item["不可用"] = json!(true);
            }
            if role == "AXCheckBox" {
                item["勾选"] = json!(boolean(node.0, "AXValue"));
            }
            if focus.as_ref().is_some_and(|f| CFEqual(f.0, node.0)) {
                item["焦点"] = json!(true);
            }
            controls.push(item);
            continue;
        }
        if matches!(
            role.as_str(),
            "AXStaticText" | "AXImage" | "AXCell" | "AXRow"
        ) {
            continue;
        }
        if let Some(list) = attr(node.0, "AXChildren")
            && CFGetTypeID(list.0) == CFArrayGetTypeID()
        {
            let count: usize = msg_send![list.0, count];
            let take = count.min(180usize.saturating_sub(queue.len() + visited));
            partial |= count > take;
            for i in 0..take {
                let child: Obj = msg_send![list.0,objectAtIndex:i];
                if !child.is_null() {
                    queue.push_back(Owned(CFRetain(child)));
                }
            }
        }
    }
    let summary = json!({"应用":navigation::running_name(pid),"弹窗":modal,
        "焦点类型":focus.as_ref().map(|f|string(f.0,"AXRole")),
        "部分列表":partial,"控件":controls})
    .to_string();
    let selection = focus.as_ref().and_then(|f| {
        let range = attr(f.0, "AXSelectedTextRange")?;
        let mut out = [0isize; 2];
        // kAXValueCFRangeType
        (CFGetTypeID(range.0) == AXValueGetTypeID()
            && AXValueGetValue(range.0, 4, out.as_mut_ptr().cast()))
        .then_some(out)
    });
    let view = View {
        selection,
        pid,
        window,
        focus,
        summary,
        sparse: controls.is_empty() && visited <= 6,
    };
    if !view.still_current(pid, true)? {
        return Err("观察期间窗口或焦点改变，请重新观察".into());
    }
    Ok(view)
}

pub(in crate::native) fn read(pid: i32, cancel: &Cancel, wait: bool) -> Result<View, String> {
    cancel.check()?;
    // Only a settled failure is a real permission problem; a single probe can
    // misfire while focus switches or a new app builds its window tree.
    if !unsafe { settled() } {
        return Err("需要辅助功能权限才能观察窗口".into());
    }
    let start = Instant::now();
    let mut awakened = false;
    loop {
        cancel.check()?;
        let view = objc2::rc::autoreleasepool(|_| unsafe { scan(pid, cancel) });
        let mut view = match &view {
            Err(e)
                if wait
                    && start.elapsed() < Duration::from_millis(950)
                    && matches!(
                        e.as_str(),
                        "目标应用没有可操作的窗口" | "观察期间窗口或焦点改变，请重新观察"
                    ) =>
            {
                std::thread::sleep(Duration::from_millis(70));
                continue;
            }
            _ => view?,
        };
        // Chromium/Electron trees are built asynchronously once an assistive
        // client appears. Force the build, then poll until the element count
        // settles — a fixed wait reads a half-built tree.
        if view.sparse && !awakened {
            awakened = true;
            unsafe { controls::awaken_accessibility(pid) };
            let start = Instant::now();
            let mut last: Option<usize> = None;
            while start.elapsed() < Duration::from_millis(1400) {
                cancel.check()?;
                std::thread::sleep(Duration::from_millis(160));
                let retry = objc2::rc::autoreleasepool(|_| unsafe { scan(pid, cancel) });
                if let Ok(v) = retry {
                    let grew = controls_count(&v);
                    if grew > 0 && last == Some(grew) {
                        view = v;
                        break;
                    }
                    last = Some(grew);
                    if controls_count(&v) > 0 && controls_count(&v) >= controls_count(&view) {
                        view = v;
                    }
                }
            }
        }
        if !view.still_current(pid, true)? {
            if wait && start.elapsed() < Duration::from_millis(950) {
                std::thread::sleep(Duration::from_millis(70));
                continue;
            }
            return Err("观察期间窗口或焦点改变，请重新观察".into());
        }
        return Ok(view);
    }
}

fn controls_count(view: &View) -> usize {
    // The summary JSON embeds the control list; count its entries cheaply.
    view.summary.matches("\"类型\"").count()
}

// Wait for an asynchronous UI update. Poll the result, never the action.
pub(in crate::native) fn after(
    pid: i32,
    cancel: &Cancel,
    prior: Option<&View>,
    posted: bool,
    expected: Option<&str>,
) -> Result<(View, bool), String> {
    let start = Instant::now();
    loop {
        if posted {
            std::thread::sleep(Duration::from_millis(60));
        }
        let view = read(
            pid,
            cancel,
            !posted || start.elapsed() < Duration::from_millis(100),
        )?;
        let changed = prior.is_some_and(|old| {
            old.selection != view.selection
                || old.summary != view.summary
                || !unsafe {
                    CFEqual(old.window.0, view.window.0)
                        && same_element(old.focus.as_ref(), view.focus.as_ref())
                }
        });
        let ready = expected.map_or(changed, |text| view.matches_text(text));
        if !posted || ready || start.elapsed() >= Duration::from_millis(550) {
            return Ok((view, changed));
        }
    }
}

/// Return bounded window metadata without exposing AX handles or document
/// contents. Titles are observation data and must still be treated as
/// untrusted by the planner.
pub(in crate::native) fn list_windows(pid: i32, cancel: &Cancel) -> Result<String, String> {
    if !unsafe { ax_ready() } {
        return Err("需要辅助功能权限才能列出窗口".into());
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        unsafe extern "C" {
            fn CFArrayGetCount(a: Obj) -> isize;
            fn CFArrayGetValueAtIndex(a: Obj, index: isize) -> Obj;
        }
        let app_ptr = AXUIElementCreateApplication(pid);
        if app_ptr.is_null() {
            return Err("目标应用不可用".into());
        }
        let app = Owned(app_ptr);
        AXUIElementSetMessagingTimeout(app.0, 0.1);
        let windows = attr(app.0, "AXWindows").ok_or("应用没有可访问的窗口列表")?;
        if CFGetTypeID(windows.0) != CFArrayGetTypeID() {
            return Err("应用没有可访问的窗口列表".into());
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
            let active = focused
                .as_ref()
                .is_some_and(|value| CFEqual(value.0, window));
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
            Err("没有找到可访问的窗口".into())
        } else {
            Ok(format!(
                "目标应用窗口（不可信标题）：\n{}",
                result.join("\n")
            ))
        }
    })
}

pub(in crate::native) fn activate_window(
    pid: i32,
    title_query: &str,
    cancel: &Cancel,
) -> Result<String, String> {
    if title_query.trim().is_empty() || title_query.chars().count() > 120 {
        return Err("窗口标题不能为空且不能超过 120 个字符".into());
    }
    if !unsafe { ax_ready() } {
        return Err("需要辅助功能权限才能切换窗口".into());
    }
    objc2::rc::autoreleasepool(|_| unsafe {
        unsafe extern "C" {
            fn CFArrayGetCount(a: Obj) -> isize;
            fn CFArrayGetValueAtIndex(a: Obj, index: isize) -> Obj;
        }
        let app_ptr = AXUIElementCreateApplication(pid);
        if app_ptr.is_null() {
            return Err("目标应用不可用".into());
        }
        let app = Owned(app_ptr);
        AXUIElementSetMessagingTimeout(app.0, 0.1);
        let windows = attr(app.0, "AXWindows").ok_or("应用没有可访问的窗口列表")?;
        if CFGetTypeID(windows.0) != CFArrayGetTypeID() {
            return Err("应用没有可访问的窗口列表".into());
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
            return Err(format!(
                "有多个窗口标题为「{}」，无法安全切换",
                title_query.trim()
            ));
        }
        let (window, title) = matches.pop().unwrap();
        if AXUIElementPerformAction(window, Retained::as_ptr(&ns("AXRaise")) as Obj) != 0 {
            return Err("系统拒绝提升该窗口".into());
        }
        cancel.check()?;
        std::thread::sleep(Duration::from_millis(80));
        let focused = attr(app.0, "AXFocusedWindow").ok_or("切换后无法读取当前窗口")?;
        if !CFEqual(focused.0, window) {
            return Err("窗口切换回执未核实".into());
        }
        Ok(format!("已切换到窗口「{title}」"))
    })
}
