// Only the worker owns AX references. No Cocoa objects cross the channel.
use super::*;
pub(super) mod observe;
pub(super) mod pilot;
pub(super) unsafe fn own_event(e: Obj) -> bool {
    let cg: Obj = msg_send![e, CGEvent];
    unsafe extern "C" {
        fn CGEventGetIntegerValueField(e: Obj, k: u32) -> i64;
    }
    if cg.is_null() {
        return false;
    }
    // 42 = kCGEventSourceUserData (pilot tag); 41 = source process id.
    // The source pid catches synthetic events even if the user-data field is
    // dropped when the event crosses process boundaries.
    CGEventGetIntegerValueField(cg, 42) == pilot::EVENT_TAG
        || CGEventGetIntegerValueField(cg, 41) == std::process::id() as i64
}
use crate::scene::{self, Region};
use crate::task::{Bounds, Cancel, Desktop, Notice, Op, Step};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: Obj) -> bool;
    static kAXTrustedCheckOptionPrompt: Obj;
    fn AXUIElementCreateApplication(pid: i32) -> Obj;
    fn AXUIElementCopyAttributeValue(el: Obj, k: Obj, v: *mut Obj) -> i32;
    fn AXUIElementIsAttributeSettable(el: Obj, k: Obj, result: *mut u8) -> i32;
    fn AXUIElementSetAttributeValue(el: Obj, k: Obj, value: Obj) -> i32;
    fn AXUIElementPerformAction(el: Obj, k: Obj) -> i32;
    fn AXUIElementCopyActionNames(el: Obj, names: *mut Obj) -> i32;
    fn AXValueGetValue(el: Obj, t: u32, v: *mut c_void) -> bool;
    fn AXValueGetTypeID() -> usize;
    fn AXUIElementSetMessagingTimeout(el: Obj, t: f32) -> i32;
    fn CFGetTypeID(o: Obj) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFRelease(o: Obj);
    fn CFRetain(o: Obj) -> Obj;
    fn CFEqual(a: Obj, b: Obj) -> bool;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: Obj;
    static kCFBooleanFalse: Obj;
}
/// 计算器基础型/科学型对同一运算符暴露不同标签（+ vs 加、= vs 等于），
/// 两侧归一到同一键再比较，任一模式的按钮都能被任一叫法命中。
fn op_label_canon(v: &str) -> &str {
    match v.trim() {
        "+" | "加" => "\u{1}加",
        "-" | "减" => "\u{1}减",
        "*" | "×" | "乘" => "\u{1}乘",
        "/" | "÷" | "除" => "\u{1}除",
        "=" | "等于" => "\u{1}等于",
        "." | "点" => "\u{1}点",
        "%" | "百分比" => "\u{1}百分比",
        "(" | "左括号" => "\u{1}左括号",
        ")" | "右括号" => "\u{1}右括号",
        _ => v.trim(),
    }
}

pub(super) unsafe fn trusted() -> bool {
    AXIsProcessTrusted()
}
// Walk up to 30 ancestors looking for an AXWebArea — Chromium's container for
// page content. Web elements need real CG clicks; AXPress silently no-ops.
unsafe fn under_web_area(node: Obj) -> bool {
    let mut keep: Vec<Owned> = Vec::new();
    let mut cur = node;
    for _ in 0..30 {
        let Some(parent) = attr(cur, "AXParent") else {
            return false;
        };
        if string(parent.0, "AXRole") == "AXWebArea" {
            return true;
        }
        cur = parent.0;
        keep.push(parent);
    }
    false
}
pub(super) unsafe fn ax_ready() -> bool {
    trusted() || usable()
}
// kAXErrorAPIDisabled is the only reply an untrusted process can get from an
// AX request. Any other reply — cannotComplete (-25204), timeout, even err==0
// with no element — proves the AX server accepted the request, so
// Accessibility is granted and the failure is transient: focus is switching or
// a freshly launched app is still building its window tree. Pure so tests can
// cover it without a live AX session.
const API_DISABLED: i32 = -25211;
fn probe_grants(err: i32) -> bool {
    err != API_DISABLED
}
// Live probe for the permission panel: a long-running process may keep the old
// cached answer after the toggle is flipped. A system-wide read that fails
// only with kAXErrorAPIDisabled (-25211) means Accessibility is usable now.
pub(super) unsafe fn usable() -> bool {
    if AXIsProcessTrusted() {
        return true;
    }
    unsafe extern "C" {
        fn AXUIElementCreateSystemWide() -> Obj;
    }
    let ptr = AXUIElementCreateSystemWide();
    if ptr.is_null() {
        return false;
    }
    let system = Owned(ptr);
    AXUIElementSetMessagingTimeout(system.0, 0.2);
    let mut probe = NIL;
    let err = AXUIElementCopyAttributeValue(
        system.0,
        Retained::as_ptr(&ns("AXFocusedApplication")) as Obj,
        &mut probe,
    );
    let ok = probe_grants(err);
    if !probe.is_null() {
        CFRelease(probe);
    }
    ok
}
// A transient probe failure (focus switching, a freshly launched app) must not
// surface as a permission error. Give the live probe a few chances to settle
// before any caller reports "no Accessibility". Worker-thread only: sleeps.
pub(super) unsafe fn settled() -> bool {
    let start = Instant::now();
    loop {
        if ax_ready() {
            return true;
        }
        if start.elapsed() >= Duration::from_millis(400) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(90));
    }
}
pub(super) unsafe fn accessibility_ready() -> bool {
    static PROMPTED: AtomicBool = AtomicBool::new(false);
    if AXIsProcessTrusted() {
        return true;
    }
    if !PROMPTED.swap(true, Ordering::Relaxed) {
        let yes: Obj = msg_send![class!(NSNumber),numberWithBool:Bool::YES];
        let options: Obj = msg_send![class!(NSDictionary),dictionaryWithObject:yes,forKey:kAXTrustedCheckOptionPrompt];
        return AXIsProcessTrustedWithOptions(options);
    }
    false
}
// Chromium/Electron apps build their AX tree lazily and only once they see an
// assistive technology in the process list. Flipping the public
// AXManualAccessibility attribute forces the build (Skydive does the same; no
// private symbols). The tree then grows asynchronously, so callers must poll
// until the element count settles before scanning.
pub(super) unsafe fn awaken_accessibility(pid: i32) {
    let app = AXUIElementCreateApplication(pid);
    if app.is_null() {
        return;
    }
    let key = ns("AXManualAccessibility");
    AXUIElementSetAttributeValue(app, Retained::as_ptr(&key) as Obj, kCFBooleanTrue);
}

// Diagnostics: print the AX tree of another process. Used during development
// to see how a third-party app exposes its controls.
pub(super) unsafe fn dump_tree(pid: i32, limit: usize, needle: &str, out: Option<&str>) {    unsafe extern "C" {
        fn AXUIElementCreateSystemWide() -> Obj;
        fn CFArrayGetCount(a: Obj) -> isize;
        fn CFArrayGetValueAtIndex(a: Obj, i: isize) -> Obj;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut summary = String::new();
    let start = Instant::now();
    if !ax_ready() {
        summary = "AX not ready\n".into();
    } else {
        let ptr = AXUIElementCreateApplication(pid);
        if ptr.is_null() {
            summary = "no app\n".into();
        } else {
            let app = Owned(ptr);
            // First contact with the target's AX server can take longer than
            // a warm client's round trip; a short timeout here reads as
            // cannotComplete for every attribute.
            AXUIElementSetMessagingTimeout(app.0, 2.);
            let mut stack: Vec<(Owned, usize)> = Vec::new();
            let mut wininfo = String::new();
            for key in [
                "AXWindows",
                "AXChildren",
                "AXFocusedWindow",
                "AXTitle",
                "AXRole",
            ] {
                let mut probe = NIL;
                let err = AXUIElementCopyAttributeValue(
                    app.0,
                    Retained::as_ptr(&ns(key)) as Obj,
                    &mut probe,
                );
                let extra =
                    if err == 0 && !probe.is_null() && CFGetTypeID(probe) == CFArrayGetTypeID() {
                        format!(" count={}", CFArrayGetCount(probe))
                    } else {
                        String::new()
                    };
                wininfo.push_str(&format!("{key}: err={err}{extra}; "));
                if !probe.is_null() {
                    CFRelease(probe);
                }
            }
            summary.push_str(&wininfo);
            summary.push('\n');
            let mut rooted = false;
            if let Some(wins) = attr(app.0, "AXWindows")
                && CFGetTypeID(wins.0) == CFArrayGetTypeID()
            {
                let count = CFArrayGetCount(wins.0);
                for i in (0..count).rev() {
                    let w = CFArrayGetValueAtIndex(wins.0, i);
                    if !w.is_null() {
                        stack.push((Owned(CFRetain(w)), 0));
                        rooted = true;
                    }
                }
            }
            if !rooted
                && let Some(kids) = attr(app.0, "AXChildren")
                && CFGetTypeID(kids.0) == CFArrayGetTypeID()
            {
                let count = CFArrayGetCount(kids.0);
                for i in (0..count).rev() {
                    let w = CFArrayGetValueAtIndex(kids.0, i);
                    if !w.is_null() {
                        stack.push((Owned(CFRetain(w)), 0));
                    }
                }
            }
            let mut n = 0usize;
            while let Some((node, depth)) = stack.pop() {
                let node = node.0;
                if n >= limit || start.elapsed().as_millis() > 5000 {
                    break;
                }
                n += 1;
                let role = string(node, "AXRole");
                let title = string(node, "AXTitle");
                let desc = string(node, "AXDescription");
                let value = string_value(node, "AXValue").unwrap_or_default();
                // The state a checkbox exposes is often a CFBoolean/CFNumber
                // that string_value cannot render — surface what the checker
                // itself would read so dumps diagnose「复选框状态未知」.
                let flag = boolean(node, "AXValue");
                let placeholder = string(node, "AXPlaceholderValue");
                let help = string(node, "AXHelp");
                let mut f = NSRect::default();
                if let Some(p) = attr(node, "AXPosition") {
                    AXValueGetValue(p.0, 1, (&mut f.origin as *mut NSPoint).cast());
                }
                if let Some(s) = attr(node, "AXSize") {
                    AXValueGetValue(s.0, 2, (&mut f.size as *mut NSSize).cast());
                }
                let clipped = value.chars().take(40).collect::<String>();
                // Chromium web checkboxes keep AXValue empty; probe where the
                // checked state actually lives before assuming it is absent.
                let probe = if matches!(role.as_str(), "AXCheckBox" | "AXRadioButton") {
                    let mut settable: u8 = 0;
                    let key = ns("AXValue");
                    let st = AXUIElementIsAttributeSettable(
                        node,
                        Retained::as_ptr(&key) as Obj,
                        &mut settable,
                    );
                    format!(
                        " mark={:?} vdesc={:?} set={st}/{settable}",
                        string(node, "AXMenuItemMarkChar"),
                        string_value(node, "AXValueDescription").unwrap_or_default()
                    )
                } else {
                    String::new()
                };
                let line = format!(
                    "{}[{role}] title={title:?} desc={desc:?} val={clipped:?} b={flag:?} ph={placeholder:?} help={help:?} @({:.0},{:.0} {:.0}x{:.0}){probe}",
                    "  ".repeat(depth),
                    f.origin.x,
                    f.origin.y,
                    f.size.width,
                    f.size.height
                );
                if needle.is_empty() || line.contains(needle) {
                    lines.push(line);
                }
                if let Some(children) = attr(node, "AXChildren")
                    && CFGetTypeID(children.0) == CFArrayGetTypeID()
                {
                    let count = CFArrayGetCount(children.0);
                    for i in (0..count).rev() {
                        let child = CFArrayGetValueAtIndex(children.0, i);
                        if !child.is_null() {
                            stack.push((Owned(CFRetain(child)), depth + 1));
                        }
                    }
                }
                let _ = AXUIElementCreateSystemWide;
            }
            summary.push_str(&format!("dumped {n} nodes in {:?}\n", start.elapsed()));
        }
    }
    if let Some(path) = out {
        let mut all = lines.join("\n");
        all.push('\n');
        all.push_str(&summary);
        let _ = std::fs::write(path, all);
    } else {
        for line in &lines {
            println!("{line}");
        }
        eprint!("{summary}");
    }
}
struct Owned(Obj);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
unsafe fn attr(o: Obj, k: &str) -> Option<Owned> {
    let mut v = NIL;
    if AXUIElementCopyAttributeValue(o, Retained::as_ptr(&ns(k)) as Obj, &mut v) == 0
        && !v.is_null()
    {
        Some(Owned(v))
    } else {
        None
    }
}
// A modal sheet owns interaction until dismissed. Never guess which of
// multiple windows should receive an action when the focus is unavailable.
unsafe fn current_window(app: Obj) -> Result<Option<Owned>, String> {
    unsafe fn unique(list: Owned) -> Result<Option<Owned>, String> {
        if CFGetTypeID(list.0) != CFArrayGetTypeID() {
            return Err("无法核实窗口列表".into());
        }
        let count: usize = msg_send![list.0, count];
        match count {
            0 => Ok(None),
            1 => {
                let node: Obj = msg_send![list.0,objectAtIndex:0usize];
                Ok((!node.is_null()).then(|| Owned(CFRetain(node))))
            }
            _ => Err("存在多个窗口，无法核实当前焦点，请先选中目标窗口".into()),
        }
    }
    let mut window = attr(app, "AXFocusedWindow");
    if window.is_none()
        && let Some(list) = attr(app, "AXWindows")
    {
        window = unique(list)?;
    }
    if let Some(w) = &window
        && let Some(sheets) = attr(w.0, "AXSheets")
        && let Some(sheet) = unique(sheets)?
    {
        return Ok(Some(sheet));
    }
    Ok(window)
}
unsafe fn string(o: Obj, k: &str) -> String {
    string_value(o, k).unwrap_or_default()
}
unsafe fn string_value(o: Obj, k: &str) -> Option<String> {
    attr(o, k)
        .filter(|v| CFGetTypeID(v.0) == CFStringGetTypeID())
        .map(|v| (&*(v.0 as *const NSString)).to_string())
}
unsafe fn boolean(o: Obj, k: &str) -> Option<bool> {
    let v = attr(o, k)?;
    let ty = CFGetTypeID(v.0);
    if ty != CFBooleanGetTypeID() && ty != CFNumberGetTypeID() {
        return None;
    }
    let n: i32 = msg_send![v.0, intValue];
    match n {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}
pub struct Target {
    node: Owned,
    window: Owned,
    frame: NSRect,
    value: Option<bool>,
    // A checkbox the app refuses to describe (Chromium web AX keeps AXValue
    // empty) but allows writing: set the wanted state directly instead of a
    // blind toggle that could undo it.
    set: Option<bool>,
    field: Option<Field>,
}
struct Field {
    app: Owned,
    focus: Option<Owned>,
    value: String,
}
unsafe fn same_element(a: Option<&Owned>, b: Option<&Owned>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => CFEqual(a.0, b.0),
        (None, None) => true,
        _ => false,
    }
}
unsafe fn has_action(o: Obj, wanted: &str) -> bool {
    let mut arr = NIL;
    if AXUIElementCopyActionNames(o, &mut arr) != 0 || arr.is_null() {
        return false;
    }
    let owned = Owned(arr);
    let count: usize = msg_send![owned.0, count];
    (0..count).any(|i| {
        let a: Obj = msg_send![owned.0, objectAtIndex: i];
        CFGetTypeID(a) == CFStringGetTypeID() && (&*(a as *const NSString)).to_string() == wanted
    })
}
fn text_role(role: &str) -> bool {
    matches!(role, "AXTextField" | "AXSearchField" | "AXTextArea")
}
// Catalyst toolbar buttons wrap the real pop-up opener in an inner
// AXMenuButton. Search a few levels deep so pressing the labeled outer
// button reaches the element that actually opens the menu.
unsafe fn menu_button_descendant(root: Obj) -> Option<Owned> {
    let mut frontier = vec![unsafe { Owned(CFRetain(root)) }];
    let mut visited = 0;
    while let Some(node) = frontier.pop() {
        visited += 1;
        if visited > 60 {
            return None;
        }
        if node.0 != root && unsafe { string(node.0, "AXRole") } == "AXMenuButton" {
            return Some(node);
        }
        if let Some(children) = unsafe { attr(node.0, "AXChildren") } {
            let count: usize = unsafe { msg_send![children.0, count] };
            for i in 0..count {
                let child: Obj = unsafe { msg_send![children.0, objectAtIndex:i] };
                // Keep every child alive: the AX array can drop them once we
                // move on, and a stale reference traps inside HIServices.
                frontier.push(unsafe { Owned(CFRetain(child)) });
            }
        }
    }
    None
}
pub struct Ax {
    pid: i32,
    tx: UiSender,
    id: u64,
    screen: NSSize,
    after: u64,
}
// One depth-first AX scan result: candidate targets with frames plus every
// named element seen, used for spatial (参照) resolution across roots.
struct Scan {
    candidates: Vec<(Owned, NSRect, NSRect)>,
    zones: Vec<Region>,
}
// Roots that may contain open menus, which live outside the focused window:
// every app window (the popup itself may be listed), menu bars, AXMenu
// children of the application element and AXShownMenu handles collected from
// buttons while scanning.
unsafe fn menu_roots(app: Obj, main: Obj, shown: Vec<Owned>) -> Vec<Owned> {
    let mut roots: Vec<Owned> = Vec::new();
    let mut keep = |r: Owned| {
        if !r.0.is_null()
            && !CFEqual(r.0, main)
            && !roots.iter().any(|x| CFEqual(x.0, r.0))
        {
            roots.push(r);
        }
    };
    if let Some(list) = attr(app, "AXWindows")
        && CFGetTypeID(list.0) == CFArrayGetTypeID()
    {
        let count: usize = msg_send![list.0, count];
        for i in 0..count {
            let w: Obj = msg_send![list.0, objectAtIndex:i];
            if !w.is_null() {
                keep(Owned(CFRetain(w)));
            }
        }
    }
    for bar in ["AXMenuBar", "AXExtrasMenuBar"] {
        if let Some(bar) = attr(app, bar) {
            keep(bar);
        }
    }
    if let Some(children) = attr(app, "AXChildren")
        && CFGetTypeID(children.0) == CFArrayGetTypeID()
    {
        let count: usize = msg_send![children.0, count];
        for i in 0..count {
            let child: Obj = msg_send![children.0, objectAtIndex:i];
            if !child.is_null() && string(child, "AXRole") == "AXMenu" {
                keep(Owned(CFRetain(child)));
            }
        }
    }
    for menu in shown {
        keep(menu);
    }
    roots
}
impl Ax {
    pub(super) fn new(pid: i32, tx: UiSender, id: u64, screen: NSSize) -> Self {
        Self {
            pid,
            tx,
            id,
            screen,
            after: 0,
        }
    }

    unsafe fn lookup(
        &self,
        step: &Step,
        cancel: &Cancel,
    ) -> Result<Option<(Target, Bounds)>, String> {
        if self.pid <= 0 || self.pid == std::process::id() as i32 {
            return Err("请先切换到目标应用，再唤起面板".into());
        }
        let ptr = AXUIElementCreateApplication(self.pid);
        if ptr.is_null() {
            return Err("目标应用已退出".into());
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
                return Err("请在系统设置 → 隐私与安全性 → 辅助功能中启用 WaLi-Skydive；若已开启仍未生效，请点电脑权限里的「重启应用」".into());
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
        let mut scan = self.scan_root(&window, step, cancel, &label, anchor, spatial, &mut shown)?;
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
            let pool: Vec<usize> = (0..candidates.len())
                .filter(|&i| on_screen(&candidates[i].1))
                .collect();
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
                .filter(|&i| {
                    (candidates[i].1.size.width * candidates[i].1.size.height) as i64 == best.1
                })
                .collect();
            if winners.len() == 1 {
                let keep = best.0;
                candidates = vec![candidates.remove(keep)];
            } else {
                return Err("多个同名控件，请指定所在行或方向".into());
            }
        }
        let Some((node, frame, _)) = candidates.pop() else {
            // 「在文本编辑中输入 X」— the label names the app itself, not a
            // control. Fall back to the focused text element, else the first
            // editable text area in the focused window (an untitled TextEdit
            // document exposes no matching title).
            if step.op == Op::Type {
                if let Some(hit) = self.document_target(&app, &window, step, cancel)? {
                    return Ok(Some(hit));
                }
            }
            return Ok(None);
        };
        // The window that actually contained the target: a menu item found in
        // a popup keeps that popup as its window, so hit() agrees later.
        let window = root;
        Self::finish_target(&app, window, node, frame, step)
    }

    // 「在文本编辑中输入 X」— the label names the app itself, not a control.
    // Prefer the focused text element; otherwise take the first editable text
    // area found in the focused window (an untitled TextEdit document exposes
    // no matching title).
    unsafe fn document_target(
        &self,
        app: &Owned,
        window: &Owned,
        step: &Step,
        cancel: &Cancel,
    ) -> Result<Option<(Target, Bounds)>, String> {
        let focused = attr(app.0, "AXFocusedUIElement");
        let node = match focused {
            Some(el) if text_role(&string(el.0, "AXRole")) => Some(el),
            _ => {
                // Breadth-first scan for the first text field in the window.
                let mut frontier = vec![Owned(CFRetain(window.0))];
                let mut found = None;
                let mut visited = 0;
                while let Some(el) = frontier.pop() {
                    visited += 1;
                    if visited > 300 {
                        break;
                    }
                    cancel.check()?;
                    if visited > 1 && text_role(&string(el.0, "AXRole")) {
                        found = Some(el);
                        break;
                    }
                    if let Some(children) = attr(el.0, "AXChildren") {
                        let count: usize = msg_send![children.0, count];
                        for i in 0..count {
                            let child: Obj = msg_send![children.0, objectAtIndex:i];
                            // Keep every child alive: the AX array can drop
                            // them once we move on (see menu_button_descendant).
                            frontier.push(Owned(CFRetain(child)));
                        }
                    }
                }
                found
            }
        };
        let Some(node) = node else {
            return Ok(None);
        };
        let mut f = NSRect::default();
        if let Some(p) = attr(node.0, "AXPosition") {
            AXValueGetValue(p.0, 1, (&mut f.origin as *mut NSPoint).cast());
        }
        if let Some(s) = attr(node.0, "AXSize") {
            AXValueGetValue(s.0, 2, (&mut f.size as *mut NSSize).cast());
        }
        Self::finish_target(app, Owned(CFRetain(window.0)), node, f, step)
    }

    // Shared tail of lookup(): validate the node for the step's operation and
    // assemble the Target plus its bounds.
    unsafe fn finish_target(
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
            if AXUIElementIsAttributeSettable(
                node.0,
                Retained::as_ptr(&key) as Obj,
                &mut writeable,
            ) == 0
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
            if string(node.0, "AXSubrole") == "AXSecureTextField"
                || boolean(node.0, "AXProtectedContent") == Some(true)
            {
                return Err("该字段受保护，无法填写".into());
            }
            let key = ns("AXValue");
            let mut settable = 0;
            let enabled = boolean(node.0, "AXEnabled");
            let rc = AXUIElementIsAttributeSettable(
                node.0,
                Retained::as_ptr(&key) as Obj,
                &mut settable,
            );
            if enabled == Some(false) || rc != 0 || settable == 0 {
                let settable = if rc == 0 {
                    settable.to_string()
                } else {
                    format!("错误{rc}")
                };
                return Err(format!(
                    "该字段无法通过辅助功能填写（role={} enabled={enabled:?} settable={settable}）",
                    string(node.0, "AXRole"),
                ));
            }
            let value = string_value(node.0, "AXValue").ok_or("无法读取字段，已停止")?;
            Some(Field {
                focus: attr(app.0, "AXFocusedUIElement"),
                app: Owned(CFRetain(app.0)),
                value,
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
            Bounds(
                frame.origin.x,
                frame.origin.y,
                frame.size.width,
                frame.size.height,
            ),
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
    ) -> Result<Scan, String> {
        let mut nodes = vec![Owned(CFRetain(root.0))];
        // The same popup is often exposed on two paths (under its opener
        // button AND as a window-level AXMenu). Visit each element once so
        // one menu never counts as duplicated targets — and cycles stay safe.
        let mut seen = std::collections::HashSet::new();
        let mut candidates = Vec::new();
        let mut zones = Vec::new();
        let start = Instant::now();
        let mut n = 0;
        while let Some(node) = nodes.pop() {
            cancel.check()?;
            let key: usize = unsafe { msg_send![node.0, hash] };
            if !seen.insert(key) {
                continue;
            }
            n += 1;
            if n > 4000 || start.elapsed().as_millis() > 3500 {
                return Err("窗口过于复杂，无法确认唯一控件".into());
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
                Op::Type => text_role(&role),
                Op::Press => {
                    matches!(
                        role.as_str(),
                        "AXButton" | "AXLink" | "AXRadioButton" | "AXPopUpButton"
                    ) || matches!(
                        role.as_str(),
                        "AXStaticText" | "AXImage" | "AXGroup" | "AXCell" | "AXRow" | "AXMenuItem"
                    ) && has_action(node.0, "AXPress")
                }
                _ => {
                    text_role(&role)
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
            let can_anchor = anchor.is_some()
                && (is_text || matches!(role.as_str(), "AXButton" | "AXLink" | "AXCheckBox"));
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
                    let (name, t, d, v, h) = (
                        side(name),
                        side(&title),
                        side(&desc),
                        side(&value),
                        side(&help),
                    );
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
                (
                    supported && named(label),
                    can_anchor && anchor.is_some_and(named),
                )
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
                if count + nodes.len() > 4000 {
                    return Err("控件过多，请缩小操作范围".into());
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
                nodes.push(menu);
            }
        }
        Ok(Scan { candidates, zones })
    }
    fn activate(
        &mut self,
        name: &str,
        launch: bool,
        baidu_query: Option<String>,
        cancel: &Cancel,
    ) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let before = video::FRAMES.load(Ordering::Relaxed);
        cancel.check()?;
        self.tx
            .send(Event::Switch(self.id, name.into(), launch, baidu_query, tx))
            .map_err(|_| "界面已退出")?;
        // Main thread enforces the activation deadline and drops the reply on takeover.
        let pid = rx.recv().map_err(|_| "已取消切换")??;
        if pid != self.pid {
            self.after = before
        }
        self.pid = pid;
        cancel.check()
    }
}
impl Desktop for Ax {
    type Target = Target;
    fn scroll(&mut self, lines: i32, cancel: &Cancel) -> Result<(), String> {
        // 本地直达滚动是用户明说的无破坏动作，pilot 层的确认自动批准；
        // 否则 15 秒无人应答失败后会升级到慢速看屏路径。
        let mut notify = |notice: Notice| {
            if let Notice::Confirm(_, _, tx, _) = notice {
                let _ = tx.send(());
            }
        };
        pilot::scroll_step(self.pid, self.screen, lines, cancel, &mut notify).map(|_| ())
    }
    fn switch(&mut self, name: &str, launch: bool, cancel: &Cancel) -> Result<(), String> {
        self.activate(name, launch, None, cancel)
    }
    fn baidu(&mut self, browser: &str, query: &str, cancel: &Cancel) -> Result<(), String> {
        self.activate(browser, true, Some(query.into()), cancel)
    }
    fn resource(&mut self, step: &Step, cancel: &Cancel) -> Result<String, String> {
        use navigation::Resource;
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .ok_or("找不到个人目录")?;
        let (resource, summary, created) = match step.op {
            Op::Document => {
                let draft = crate::document::Draft {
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
                let file = draft.create(&root)?;
                let name = file.file_name().unwrap().to_string_lossy().into_owned();
                (
                    Resource::Document(file),
                    format!(
                        "已写入并核对「{name}」 · {} 字",
                        draft.content.chars().count()
                    ),
                    true,
                )
            }
            Op::Folder => {
                let path = home.join(crate::navigation::folder(&step.label).ok_or("未识别目录")?);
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
                Resource::Web(step.text.clone().ok_or("缺少网址")?),
                format!("浏览器已接收「{}」的访问请求", step.label),
                false,
            ),
            _ => return Err("不支持的资源类型".into()),
        };
        let (tx, rx) = mpsc::channel();
        cancel.check()?;
        self.tx
            .send(Event::Resource(self.id, resource, tx))
            .map_err(|_| "界面已退出")?;
        let result = rx.recv().map_err(|_| "已取消打开")?;
        self.pid = result.map_err(|e| {
            if created {
                format!("{summary}，但打开失败。{e}")
            } else {
                e
            }
        })?;
        cancel.check()?;
        Ok(if created {
            format!("{summary} · 文本编辑已激活")
        } else {
            summary
        })
    }
    fn mark(&mut self, label: &str, cancel: &Cancel) -> Result<Bounds, String> {
        let start = Instant::now();
        let mut after = self.after;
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
    fn press(&mut self, step: &Step, target: Target, cancel: &Cancel) -> Result<(), String> {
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
            self.after = video::FRAMES.load(Ordering::Relaxed);
            let mut node = now.node.0;
            // Chromium web content ignores AXPress (reports success, fires no
            // event) and silently drops AXValue writes on checkboxes — a real
            // CG click is the only reliable actuator inside an AXWebArea.
            let web = under_web_area(node);
            let role = string(node, "AXRole");
            let at = |f: NSRect| {
                NSPoint::new(
                    f.origin.x + f.size.width / 2.,
                    f.origin.y + f.size.height / 2.,
                )
            };
            if web && matches!(role.as_str(), "AXButton" | "AXLink" | "AXRadioButton") {
                return pilot::cg_click(self.pid, at(now.frame));
            }
            // Chromium web checkboxes keep AXValue unreadable but writable —
            // set the wanted state directly. A blind AXPress toggle could
            // undo the user's desired state when the current one is unknown.
            if let Some(wanted) = now.set {
                let key = ns("AXValue");
                if AXUIElementSetAttributeValue(
                    node,
                    Retained::as_ptr(&key) as Obj,
                    if wanted {
                        kCFBooleanTrue
                    } else {
                        kCFBooleanFalse
                    },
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
                    None if web => return pilot::cg_click(self.pid, at(now.frame)),
                    None => return Ok(()),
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
                let at = NSPoint::new(
                    f.origin.x + f.size.width / 2.,
                    f.origin.y + f.size.height / 2.,
                );
                return pilot::cg_click(self.pid, at);
            }
            // Keep the replacement element alive for the whole press below.
            let inner = if string(node, "AXRole") != "AXMenuButton" {
                unsafe { menu_button_descendant(node) }
            } else {
                None
            };
            if let Some(i) = &inner {
                node = i.0;
            }
            let press_ok =
                AXUIElementPerformAction(node, Retained::as_ptr(&ns("AXPress")) as Obj) == 0;
            if !press_ok
                && AXUIElementPerformAction(node, Retained::as_ptr(&ns("AXShowMenu")) as Obj) == 0
            {
                return Ok(());
            }
            if press_ok {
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
    ) -> Result<(), String> {
        objc2::rc::autoreleasepool(|_| unsafe {
            let (now, _) = self.lookup(step, cancel)?.ok_or("原字段已消失")?;
            let before = target.field.ok_or("原字段无法核对")?;
            let field = now.field.ok_or("当前字段无法核对")?;
            if !CFEqual(target.node.0, now.node.0)
                || !CFEqual(target.window.0, now.window.0)
                || target.frame != now.frame
                || !same_element(before.focus.as_ref(), field.focus.as_ref())
                || before.value != field.value
            {
                return Err("字段、焦点或字段内容已变化，已取消填写".into());
            }
            let front = active();
            if front != self.pid && front != std::process::id() as i32 {
                return Err("目标应用已离开前台，已取消填写".into());
            }
            let key = ns("AXValue");
            let value = ns(text);
            cancel.check()?;
            if field.value == text {
                return Ok(());
            }
            let result = AXUIElementSetAttributeValue(
                now.node.0,
                Retained::as_ptr(&key) as Obj,
                Retained::as_ptr(&value) as Obj,
            );
            if result != 0 {
                return Err("填写结果未知，已停止，请核对字段".into());
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                cancel.check()?;
                let front = active();
                let window = attr(field.app.0, "AXFocusedWindow");
                if (front != self.pid && front != std::process::id() as i32)
                    || !same_element(window.as_ref(), Some(&now.window))
                {
                    return Err("填写后目标窗口已变化，请核对字段".into());
                }
                if string_value(now.node.0, "AXValue").as_deref() == Some(text) {
                    return cancel.check();
                }
                if Instant::now() >= deadline {
                    return Err("未能读回预期文字，已停止，请核对字段".into());
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        })
    }
}

#[cfg(test)]
mod probe_tests {
    use super::probe_grants;

    // Only kAXErrorAPIDisabled means Accessibility is off; every other reply
    // proves the AX server accepted the request from this process.
    #[test]
    fn only_api_disabled_denies_permission() {
        assert!(!probe_grants(-25211));
        assert!(probe_grants(0));
        // cannotComplete: no focused application can be resolved (focus
        // switching, freshly launched app building its window tree).
        assert!(probe_grants(-25204));
        // timeout, attribute unsupported, no window, invalid UI element.
        for err in [-25201, -25202, -25203, -25205, -25208, -25210] {
            assert!(probe_grants(err), "err {err} must not deny permission");
        }
    }
}
