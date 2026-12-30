// [INPUT]: 系统辅助功能与事件权限。
// [OUTPUT]: 检查授权并导出控件树。
// [POS]: 由 native/controls.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

pub(in crate::native) unsafe fn trusted() -> bool {
    AXIsProcessTrusted()
}
// Posting synthetic key/mouse events needs a separate preflight from AX
// read/write: a process can read windows yet still be denied event posting.
pub(in crate::native) fn event_access() -> bool {
    unsafe { CGPreflightPostEventAccess() }
}
// Walk up to 30 ancestors looking for an AXWebArea — Chromium's container for
// page content. Web elements need real CG clicks; AXPress silently no-ops.
pub(super) unsafe fn under_web_area(node: Obj) -> bool {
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
pub(in crate::native) unsafe fn ax_ready() -> bool {
    trusted() || usable()
}
// kAXErrorAPIDisabled is the only reply an untrusted process can get from an
// AX request. Any other reply — cannotComplete (-25204), timeout, even err==0
// with no element — proves the AX server accepted the request, so
// Accessibility is granted and the failure is transient: focus is switching or
// a freshly launched app is still building its window tree. Pure so tests can
// cover it without a live AX session.
const API_DISABLED: i32 = -25211;
pub(in crate::native) fn probe_grants(err: i32) -> bool {
    err != API_DISABLED
}
// Live probe for the permission panel: a long-running process may keep the old
// cached answer after the toggle is flipped. A system-wide read that fails
// only with kAXErrorAPIDisabled (-25211) means Accessibility is usable now.
pub(in crate::native) unsafe fn usable() -> bool {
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
pub(in crate::native) unsafe fn settled() -> bool {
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
pub(in crate::native) unsafe fn accessibility_ready() -> bool {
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
pub(in crate::native) unsafe fn awaken_accessibility(pid: i32) {
    let app = AXUIElementCreateApplication(pid);
    if app.is_null() {
        return;
    }
    let key = ns("AXManualAccessibility");
    AXUIElementSetAttributeValue(app, Retained::as_ptr(&key) as Obj, kCFBooleanTrue);
}

// Request activation of an existing PID without a LaunchServices reopen.
// The caller independently checks the foreground PID and window afterwards.
pub(in crate::native) unsafe fn request_frontmost(pid: i32) {
    if pid <= 0 || !ax_ready() {
        return;
    }
    let raw = AXUIElementCreateApplication(pid);
    if raw.is_null() {
        return;
    }
    let app = Owned(raw);
    AXUIElementSetMessagingTimeout(app.0, 0.12);
    AXUIElementSetAttributeValue(app.0, Retained::as_ptr(&ns("AXFrontmost")) as Obj, kCFBooleanTrue);
    if let Some(window) = attr(app.0, "AXFocusedWindow") {
        AXUIElementPerformAction(window.0, Retained::as_ptr(&ns("AXRaise")) as Obj);
    }
}

// Diagnostics: print the AX tree of another process. Used during development
// to see how a third-party app exposes its controls.
pub(in crate::native) unsafe fn dump_tree(pid: i32, limit: usize, needle: &str, out: Option<&str>) {
    unsafe extern "C" {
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
            for key in ["AXWindows", "AXChildren", "AXFocusedWindow", "AXTitle", "AXRole"] {
                let mut probe = NIL;
                let err = AXUIElementCopyAttributeValue(app.0, Retained::as_ptr(&ns(key)) as Obj, &mut probe);
                let extra = if err == 0 && !probe.is_null() && CFGetTypeID(probe) == CFArrayGetTypeID() {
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
            let mut visited: std::collections::HashMap<usize, Vec<Owned>> = std::collections::HashMap::new();
            while let Some((node, depth)) = stack.pop() {
                let node = node.0;
                if n >= limit || start.elapsed().as_millis() > 5000 {
                    break;
                }
                let hash = CFHash(node);
                if visited
                    .get(&hash)
                    .is_some_and(|bucket| bucket.iter().any(|seen| CFEqual(seen.0, node)))
                {
                    continue;
                }
                visited.entry(hash).or_default().push(Owned(CFRetain(node)));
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
                    let st = AXUIElementIsAttributeSettable(node, Retained::as_ptr(&key) as Obj, &mut settable);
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
