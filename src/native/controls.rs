// Only the worker owns AX references. No Cocoa objects cross the channel.
use super::*;
pub(super) mod clipboard;
pub(super) mod observe;
pub(super) mod pilot;
use std::collections::{HashMap, VecDeque};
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
use crate::task::{Bounds, Cancel, Desktop, Notice, Op, Step, WaitProbe};
use std::{
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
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
    fn CFHash(o: Obj) -> usize;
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
pub(super) fn probe_grants(err: i32) -> bool {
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
pub(super) unsafe fn dump_tree(pid: i32, limit: usize, needle: &str, out: Option<&str>) {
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
            let mut visited: std::collections::HashMap<usize, Vec<Owned>> =
                std::collections::HashMap::new();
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
pub(super) struct Owned(pub(super) Obj);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
impl Clone for Owned {
    fn clone(&self) -> Self {
        Self(unsafe { CFRetain(self.0) })
    }
}
pub(super) unsafe fn attr(o: Obj, k: &str) -> Option<Owned> {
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
pub(super) unsafe fn current_window(app: Obj) -> Result<Option<Owned>, String> {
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
pub(super) unsafe fn string_value(o: Obj, k: &str) -> Option<String> {
    attr(o, k)
        .filter(|v| CFGetTypeID(v.0) == CFStringGetTypeID())
        .map(|v| (&*(v.0 as *const NSString)).to_string())
}
pub(super) unsafe fn boolean(o: Obj, k: &str) -> Option<bool> {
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
/// Only conservative generic labels may fall back to a window's unique text
/// editor. A concrete label that failed lookup (for example「搜索框」on a page
/// with a differently named search field) must never silently retarget the
/// first text control in the window.
pub(super) fn allows_document_fallback(label: &str) -> bool {
    matches!(
        label.trim().to_ascii_lowercase().as_str(),
        "主输入区"
            | "当前输入区"
            | "唯一编辑区"
            | "聊天输入框"
            | "消息输入框"
            | "编辑区"
            | "输入区"
            | "main input"
            | "current input"
            | "only editor"
            | "message input"
            | "chat input"
            | "editor"
    )
}
struct Field {
    app: Owned,
    focus: Option<Owned>,
    value: String,
    frame: NSRect,
    direct_write: bool,
    identity: Option<DraftFieldIdentity>,
}

impl Field {
    fn owned(&self) -> Option<&DraftFieldIdentity> {
        (!self.value.is_empty())
            .then_some(self.identity.as_ref())
            .flatten()
            .filter(|identity| ledger_owner(identity, &self.value))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FillMismatch {
    Exact,
    Unchanged,
    Prefix,
    UnknownNonEmpty,
    Empty,
    StateChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FillResult {
    pub category: FillMismatch,
    pub expected_chars: usize,
    pub actual_chars: usize,
    pub expected_lines: usize,
    pub actual_lines: usize,
    pub first_diff: Option<usize>,
}

pub(super) const READBACK_SCAN_INTERVAL_MS: u64 = 180;
pub(super) const READBACK_EMPTY_PASTE_AT_MS: u64 = 700;
pub(super) const READBACK_DEADLINE_MS: u64 = 2500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadbackScan {
    None,
    Periodic,
    PrePaste,
    Final,
}

/// Pure scheduling for delayed AX readback. Once any non-Unchanged state is
/// observed, scanning is sticky: a later Unchanged snapshot from the original
/// node must not stop the search for a replacement node. An untouched empty
/// field gets one strict pre-paste scan at 700ms, and every phase gets a final
/// strict scan before the bounded wait expires.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ReadbackSchedule {
    scanning: bool,
    last_scan_ms: Option<u64>,
    pre_paste_scanned: bool,
    final_scan_done: bool,
}

impl ReadbackSchedule {
    pub(super) fn decide(
        &mut self,
        category: FillMismatch,
        empty_original: bool,
        elapsed_ms: u64,
    ) -> ReadbackScan {
        self.decide_inner(category, empty_original, elapsed_ms)
    }

    pub(super) fn decide_after_paste(
        &mut self,
        category: FillMismatch,
        elapsed_ms: u64,
    ) -> ReadbackScan {
        // A paste is already the fallback action. Verification starts sticky:
        // rich editors may replace the focused node while the original node
        // temporarily continues to report its unchanged empty value. Never
        // request another pre-paste scan once paste has been submitted.
        self.scanning = true;
        self.decide_inner(category, false, elapsed_ms)
    }

    fn decide_inner(
        &mut self,
        category: FillMismatch,
        allow_pre_paste: bool,
        elapsed_ms: u64,
    ) -> ReadbackScan {
        if category != FillMismatch::Unchanged {
            self.scanning = true;
        }
        if self.final_scan_done {
            return ReadbackScan::None;
        }
        if elapsed_ms >= READBACK_DEADLINE_MS {
            self.scanning = true;
            self.final_scan_done = true;
            self.last_scan_ms = Some(elapsed_ms);
            return ReadbackScan::Final;
        }
        if allow_pre_paste
            && category == FillMismatch::Unchanged
            && elapsed_ms >= READBACK_EMPTY_PASTE_AT_MS
            && !self.pre_paste_scanned
        {
            self.scanning = true;
            self.pre_paste_scanned = true;
            self.last_scan_ms = Some(elapsed_ms);
            return ReadbackScan::PrePaste;
        }
        if self.scanning
            && self
                .last_scan_ms
                .is_none_or(|at| elapsed_ms.saturating_sub(at) >= READBACK_SCAN_INTERVAL_MS)
        {
            self.last_scan_ms = Some(elapsed_ms);
            return ReadbackScan::Periodic;
        }
        ReadbackScan::None
    }

    pub(super) fn finish_scan(&mut self, elapsed_ms: u64) {
        self.last_scan_ms = Some(elapsed_ms);
        // A periodic scan that crossed the deadline is itself the required
        // final full-window scan; do not immediately scan the same window a
        // second time.
        if elapsed_ms >= READBACK_DEADLINE_MS {
            self.final_scan_done = true;
        }
    }

    pub(super) fn final_scan_done(&self) -> bool {
        self.final_scan_done
    }
}

pub(super) fn readback_elapsed_ms(start: Instant) -> u64 {
    start.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
}

fn line_count(text: &str) -> usize {
    text.split('\n').count()
}

fn first_difference(expected: &str, actual: &str) -> Option<usize> {
    expected
        .chars()
        .zip(actual.chars())
        .position(|(a, b)| a != b)
        .or_else(|| {
            (expected.chars().count() != actual.chars().count()).then(|| {
                expected
                    .chars()
                    .zip(actual.chars())
                    .take_while(|(a, b)| a == b)
                    .count()
            })
        })
}

/// Return whether a target control preserved all expected content. Rich
/// editors such as Codex may insert paragraph breaks around autolinked URLs
/// after accepting a plain/markdown paste. For an AXTextArea only, accept a
/// target that added line breaks when every non-newline character remains
/// byte-for-byte identical and in the same order. Removing content, changing
/// spaces/tabs/punctuation, or dropping a line break is never accepted.
pub(super) fn text_content_match(
    expected: &str,
    actual: &str,
    allow_extra_line_breaks: bool,
) -> (bool, bool) {
    if expected == actual {
        return (true, false);
    }
    let expected_norm;
    let actual_norm;
    let expected = if expected.contains('\r') {
        expected_norm = expected.replace("\r\n", "\n").replace('\r', "\n");
        expected_norm.as_str()
    } else {
        expected
    };
    let actual = if actual.contains('\r') {
        actual_norm = actual.replace("\r\n", "\n").replace('\r', "\n");
        actual_norm.as_str()
    } else {
        actual
    };
    if expected == actual {
        return (true, false);
    }
    if !allow_extra_line_breaks {
        return (false, false);
    }
    let expected_breaks = expected.chars().filter(|c| *c == '\n').count();
    let actual_breaks = actual.chars().filter(|c| *c == '\n').count();
    if actual_breaks <= expected_breaks {
        return (false, false);
    }
    let same_content = expected
        .chars()
        .filter(|c| *c != '\n')
        .eq(actual.chars().filter(|c| *c != '\n'));
    (same_content, same_content)
}

fn newline_adjusted(expected: &str, actual: &str) -> bool {
    expected != actual && text_content_match(expected, actual, true).1
}

/// Compare editable text without trimming, whitespace folding or case
/// changes. The returned metadata never contains the field contents.
pub(super) fn classify_fill(
    expected: &str,
    before: &str,
    actual: &str,
    state_changed: bool,
    allow_extra_line_breaks: bool,
) -> FillResult {
    let base = FillResult {
        category: FillMismatch::Exact,
        expected_chars: expected.chars().count(),
        actual_chars: actual.chars().count(),
        expected_lines: line_count(expected),
        actual_lines: line_count(actual),
        first_diff: first_difference(expected, actual),
    };
    let (matches, _) = text_content_match(expected, actual, allow_extra_line_breaks);
    if matches {
        // A direct AXValue readback from the original field is stronger
        // evidence than ancillary focus/window churn. Rich editors such as
        // Codex may replace their focused UI element or resize the window
        // immediately after accepting a long write, while the original node
        // still exposes the exact committed text. Treating that churn as a
        // failure turns a verified write into a false "result unknown".
        return base;
    }
    if state_changed {
        return FillResult {
            category: FillMismatch::StateChanged,
            ..base
        };
    }
    let category = if before == actual {
        FillMismatch::Unchanged
    } else if actual.is_empty() {
        FillMismatch::Empty
    } else if expected.starts_with(actual) {
        FillMismatch::Prefix
    } else {
        FillMismatch::UnknownNonEmpty
    };
    FillResult { category, ..base }
}

/// The control roles for which a strict AX readback can be trusted. Custom
/// inputs may omit a settable AXValue and therefore need a separate protocol.
pub(super) fn ax_text_role(role: &str) -> bool {
    matches!(role, "AXTextField" | "AXSearchField" | "AXTextArea")
}

pub(super) struct ScannedTextNode {
    pub node: Option<Owned>,
    pub frame: Option<NSRect>,
    pub role: String,
    pub protected: bool,
    pub enabled: bool,
    pub available: bool,
    pub value: Option<String>,
    #[cfg(test)]
    test_node: Option<u64>,
}

pub(super) struct WindowContentMatch {
    pub matches: usize,
    pub adjusted: bool,
    pub value: Option<String>,
    pub node: Option<Owned>,
    pub frame: Option<NSRect>,
    pub target_confirmed: bool,
}

pub(super) struct WindowTextScan {
    pub app_foreground: bool,
    pub window_unchanged: bool,
    pub complete: bool,
    pub protected_seen: bool,
    pub nodes: usize,
    pub candidates: Vec<ScannedTextNode>,
}

#[derive(Clone, Copy)]
enum NodeToken<'a> {
    Ax(&'a Owned),
    #[cfg(test)]
    Test(u64),
}

#[derive(Clone, Copy)]
struct WindowMatchProvenance<'a> {
    original: Option<NodeToken<'a>>,
    original_frame: Option<NSRect>,
    original_role: &'a str,
    target_focus: Option<NodeToken<'a>>,
    current_focus: Option<NodeToken<'a>>,
}

fn scanned_node_is(node: &ScannedTextNode, token: NodeToken<'_>) -> bool {
    match token {
        NodeToken::Ax(expected) => node
            .node
            .as_ref()
            .is_some_and(|candidate| unsafe { CFEqual(expected.0, candidate.0) }),
        #[cfg(test)]
        NodeToken::Test(expected) => node.test_node == Some(expected),
    }
}

/// Compare scanned editable values with the requested write. `matches` is the
/// total number of unprotected usable text nodes carrying the expected value;
/// `target_matches` counts only nodes that can be tied to the original write
/// target. A same-value field elsewhere in the window is evidence of duplicate
/// content, never evidence that the original field accepted the write.
fn window_content_matches(
    expected: &str,
    scan: &WindowTextScan,
    target: WindowMatchProvenance<'_>,
) -> WindowContentMatch {
    let mut matches = 0usize;
    let mut newline_adjusted = false;
    let mut first_value = None;
    let mut first_node = None;
    let mut first_frame = None;
    let mut target_matches = 0usize;
    let mut target_value = None;
    let mut target_node = None;
    let mut target_frame = None;
    let original_present = target
        .original
        .is_some_and(|original| scan.candidates.iter().any(|node| scanned_node_is(node, original)));
    for node in &scan.candidates {
        let Some(value) = node.value.as_deref() else {
            continue;
        };
        let matched =
            ax_text_role(&node.role) && node.enabled && node.available && !node.protected && {
                let (ok, adjusted) = text_content_match(expected, value, node.role == "AXTextArea");
                newline_adjusted |= adjusted;
                ok
            };
        if matched {
            matches += 1;
            if matches == 1 {
                first_value = Some(value.to_owned());
                first_node = node
                    .node
                    .as_ref()
                    .map(|node| Owned(unsafe { CFRetain(node.0) }));
                first_frame = node.frame;
            }
            let same_original = target
                .original
                .is_some_and(|original| scanned_node_is(node, original));
            let same_frame = target
                .original_frame
                .zip(node.frame)
                .is_some_and(|(a, b)| a == b);
            let same_role = target.original_role == node.role;
            let same_known_focus = target
                .target_focus
                .is_some_and(|focus| scanned_node_is(node, focus))
                || target
                    .current_focus
                    .is_some_and(|focus| scanned_node_is(node, focus));
            // A replacement node is accepted only at the original geometry,
            // with the original role. If the old AX node still exists and
            // exposes a different value, the replacement must also be the
            // known focused target so a second control at the same frame can
            // never spoof a successful write.
            let replacement = !same_original
                && same_role
                && same_frame
                && (!original_present || same_known_focus);
            if same_original || replacement {
                target_matches += 1;
                if target_matches == 1 {
                    target_value = Some(value.to_owned());
                    target_node = node
                        .node
                        .as_ref()
                        .map(|node| Owned(unsafe { CFRetain(node.0) }));
                    target_frame = node.frame;
                }
            }
        }
    }
    let unique = matches == 1;
    let proven_matches = if target.original.is_some() {
        target_matches
    } else {
        matches
    };
    let target_confirmed = proven_matches == 1 && unique;
    let selected_value = if target_confirmed {
        if target_matches == 1 {
            target_value
        } else {
            first_value
        }
    } else {
        None
    };
    let selected_node = if target_confirmed {
        if target_matches == 1 {
            target_node
        } else {
            first_node
        }
    } else {
        None
    };
    let selected_frame = if target_confirmed {
        if target_matches == 1 {
            target_frame
        } else {
            first_frame
        }
    } else {
        None
    };
    WindowContentMatch {
        matches,
        adjusted: newline_adjusted,
        value: selected_value,
        node: selected_node,
        frame: selected_frame,
        target_confirmed,
    }
}

pub(super) fn window_text_confirms(expected: &str, scan: &WindowTextScan) -> bool {
    if !window_context_valid(scan) {
        return false;
    }
    let matched = window_content_matches(
        expected,
        scan,
        WindowMatchProvenance {
            original: None,
            original_frame: None,
            original_role: "",
            target_focus: None,
            current_focus: None,
        },
    );
    matched.matches == 1 && matched.target_confirmed
}

fn window_context_valid(scan: &WindowTextScan) -> bool {
    scan.app_foreground
        && scan.window_unchanged
        && scan.complete
        && !scan.protected_seen
        && !scan.candidates.iter().any(|node| node.protected)
}

/// Read-only full-window scan for an editor that replaced its focused AX
/// node after accepting the write. The scan is bounded by node count and wall
/// time, throttled by callers rather than driven from the fast readback loop,
/// and never records or returns field contents.
pub(super) unsafe fn replacement_window_readback(
    pid: i32,
    app: Obj,
    window: &Owned,
    window_frame: NSRect,
    cancel: &Cancel,
) -> Result<WindowTextScan, String> {
    const NODE_LIMIT: usize = 1800;
    const TIME_LIMIT: Duration = Duration::from_millis(900);
    const CANDIDATE_LIMIT: usize = 24;
    cancel.check()?;
    let front = active();
    let app_foreground = front == pid || front == std::process::id() as i32;
    if !app_foreground {
        return Ok(WindowTextScan {
            app_foreground: false,
            window_unchanged: false,
            complete: false,
            protected_seen: false,
            nodes: 0,
            candidates: Vec::new(),
        });
    }
    let window_before = current_window(app).ok().flatten();
    let frame_before = pilot::frame_of(window.0);
    let window_unchanged = window_before
        .as_ref()
        .is_some_and(|current| CFEqual(current.0, window.0))
        && frame_before == Some(window_frame);
    if !window_unchanged {
        return Ok(WindowTextScan {
            app_foreground: true,
            window_unchanged: false,
            complete: false,
            protected_seen: false,
            nodes: 0,
            candidates: Vec::new(),
        });
    }

    let start = Instant::now();
    let mut stack = vec![Owned(CFRetain(window.0))];
    let mut nodes = 0usize;
    let mut complete = true;
    let mut protected_seen = false;
    let mut candidates = Vec::new();
    while let Some(node) = stack.pop() {
        cancel.check()?;
        if nodes >= NODE_LIMIT || start.elapsed() >= TIME_LIMIT {
            complete = false;
            break;
        }
        nodes += 1;
        if string(node.0, "AXSubrole") == "AXSecureTextField"
            || boolean(node.0, "AXProtectedContent") == Some(true)
        {
            protected_seen = true;
            continue;
        }
        if boolean(node.0, "AXHidden") == Some(true) || boolean(node.0, "AXVisible") == Some(false)
        {
            continue;
        }
        let role = string(node.0, "AXRole");
        if ax_text_role(&role) {
            let enabled = boolean(node.0, "AXEnabled") != Some(false);
            let available = enabled
                && boolean(node.0, "AXHidden") != Some(true)
                && boolean(node.0, "AXVisible") != Some(false);
            let value = string_value(node.0, "AXValue");
            if candidates.len() < CANDIDATE_LIMIT {
                candidates.push(ScannedTextNode {
                    node: Some(Owned(CFRetain(node.0))),
                    frame: pilot::frame_of(node.0),
                    role,
                    protected: false,
                    enabled,
                    available,
                    value,
                    #[cfg(test)]
                    test_node: None,
                });
            } else {
                complete = false;
                break;
            }
            continue;
        }
        if let Some(children) = attr(node.0, "AXChildren")
            && CFGetTypeID(children.0) == CFArrayGetTypeID()
        {
            let count: usize = msg_send![children.0, count];
            if count > NODE_LIMIT.saturating_sub(nodes + stack.len()) {
                complete = false;
            }
            for i in (0..count).rev() {
                let child: Obj = msg_send![children.0, objectAtIndex:i];
                if !child.is_null() {
                    if stack.len() >= NODE_LIMIT {
                        complete = false;
                        break;
                    }
                    stack.push(Owned(CFRetain(child)));
                }
            }
        }
    }
    let window_after = current_window(app).ok().flatten();
    let window_unchanged = window_unchanged
        && window_after
            .as_ref()
            .is_some_and(|current| CFEqual(current.0, window.0))
        && pilot::frame_of(window.0) == Some(window_frame);
    let complete = complete && start.elapsed() < TIME_LIMIT;
    let front = active();
    let app_foreground = app_foreground && (front == pid || front == std::process::id() as i32);
    Ok(WindowTextScan {
        app_foreground,
        window_unchanged,
        complete,
        protected_seen,
        nodes,
        candidates,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OriginalTextState {
    Exact,
    Equivalent,
    Empty,
    Other,
}

pub(super) struct TextReadback {
    pub original_state: OriginalTextState,
    pub focus_present: bool,
    pub focus_role: String,
    pub focus_protected: bool,
    pub focus_value_exact: bool,
    pub app_foreground: bool,
    pub window_unchanged: bool,
    pub scan_attempted: bool,
    pub scan_complete: bool,
    pub scan_truncated: bool,
    pub protected_seen: bool,
    pub nodes: usize,
    pub exact_matches: usize,
    pub newline_adjusted: bool,
    pub confirmed: bool,
    // Internal write evidence. These fields are never emitted in metrics and
    // contain the real AXValue read back from the field, which may differ
    // from the requested text because rich editors normalize line breaks.
    pub(super) exact_value: Option<String>,
    pub(super) exact_node: Option<Owned>,
    pub(super) exact_frame: Option<NSRect>,
    // True only when the exact evidence was tied back to the original target
    // by node identity, same-frame replacement provenance, or the original
    // focused element. Ledger ownership must never be recorded from a mere
    // window-wide text match.
    pub(super) exact_proven: bool,
}

/// Only an untouched, previously empty text field may receive the single
/// paste fallback, and only after a complete strict window scan proved there
/// was no exact replacement node, no protected content, no truncation and no
/// state change. Focus is rechecked by the caller immediately before paste.
pub(super) fn may_paste_after_strict_scan(
    result: FillResult,
    before: &str,
    focus_unchanged: bool,
    readback: &TextReadback,
) -> bool {
    result.category == FillMismatch::Unchanged
        && before.is_empty()
        && focus_unchanged
        && readback.original_state == OriginalTextState::Empty
        && readback.app_foreground
        && readback.window_unchanged
        && readback.focus_present
        && ax_text_role(&readback.focus_role)
        && !readback.focus_protected
        && !readback.focus_value_exact
        && readback.scan_attempted
        && readback.scan_complete
        && !readback.scan_truncated
        && !readback.protected_seen
        && readback.exact_matches == 0
        && !readback.confirmed
}

/// A read-only empty text target may receive a paste, but only when every
/// precondition is independently rechecked. Direct-write targets keep the
/// existing AXValue protocol; protected, non-text, disabled or non-empty
/// fields never enter the paste path.
pub(super) fn readonly_paste_preconditions(
    direct_write: bool,
    before: &str,
    target: &str,
    role: &str,
    enabled: Option<bool>,
    protected: bool,
    identity: Option<&DraftFieldIdentity>,
    owned_identity: Option<&DraftFieldIdentity>,
    ledger_matches: bool,
) -> bool {
    !direct_write
        && ax_text_role(role)
        && enabled != Some(false)
        && !protected
        && before != target
        && if before.is_empty() {
            owned_identity.is_none()
        } else {
            owned_identity.is_some_and(|owned| identity == Some(owned) && ledger_matches)
        }
}

/// The complete write decision for a literal text edit. This is deliberately
/// independent of the AC action that found the node: lookup and submission
/// both derive the same plan, so a changed field can never fall through to a
/// less strict write path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WritePlan {
    NoOp,
    DirectWrite,
    ReadonlyPaste,
    ReplaceOwnedDirect,
    ReplaceOwnedPaste,
    RejectProtected,
    RejectDisabled,
    RejectNonText,
    RejectUnknownValue,
    RejectExistingDraft,
}

pub(super) fn write_plan(
    role: &str,
    enabled: Option<bool>,
    protected: bool,
    direct_write: bool,
    before: Option<&str>,
    target: &str,
) -> WritePlan {
    write_plan_for_owner(
        role,
        enabled,
        protected,
        direct_write,
        before,
        target,
        false,
    )
}

pub(super) fn write_plan_for_owner(
    role: &str,
    enabled: Option<bool>,
    protected: bool,
    direct_write: bool,
    before: Option<&str>,
    target: &str,
    owned_draft: bool,
) -> WritePlan {
    if protected {
        return WritePlan::RejectProtected;
    }
    if enabled == Some(false) {
        return WritePlan::RejectDisabled;
    }
    if !text_role(role) {
        return WritePlan::RejectNonText;
    }
    let Some(before) = before else {
        return WritePlan::RejectUnknownValue;
    };
    if before == target {
        WritePlan::NoOp
    } else if before.is_empty() {
        if direct_write {
            WritePlan::DirectWrite
        } else {
            WritePlan::ReadonlyPaste
        }
    } else if owned_draft {
        if direct_write {
            WritePlan::ReplaceOwnedDirect
        } else {
            WritePlan::ReplaceOwnedPaste
        }
    } else {
        WritePlan::RejectExistingDraft
    }
}

/// The only permitted fallback after an AXValue write to an originally empty
/// field returned success without producing a readable value. This predicate
/// is deliberately narrower than `readonly_paste_preconditions`: it only
/// applies to `DirectWrite`, never to an owned-draft replacement, and it
/// requires direct writability instead of rejecting it.
pub(super) fn strict_direct_paste_preconditions(
    direct_write: bool,
    before: &str,
    target: &str,
    role: &str,
    enabled: Option<bool>,
    protected: bool,
) -> bool {
    direct_write
        && before.is_empty()
        && before != target
        && ax_text_role(role)
        && enabled != Some(false)
        && !protected
}

pub(super) fn write_plan_error(plan: WritePlan) -> &'static str {
    match plan {
        WritePlan::RejectProtected => "该字段受保护，无法填写",
        WritePlan::RejectDisabled => "该字段不可用，无法填写",
        WritePlan::RejectNonText => "目标不是文本编辑区，已停止",
        WritePlan::RejectUnknownValue => "无法读取字段原值，已停止",
        WritePlan::RejectExistingDraft => "目标字段已有未知草稿，拒绝覆盖",
        WritePlan::NoOp
        | WritePlan::DirectWrite
        | WritePlan::ReadonlyPaste
        | WritePlan::ReplaceOwnedDirect
        | WritePlan::ReplaceOwnedPaste => "",
    }
}

// Draft ownership is deliberately scoped to the process that wrote the text.
// Restarting WaLi (or changing PID/window/field geometry) must lose ownership
// instead of guessing from history or content. Only identity and fingerprints
// are retained; draft bodies and user-entered text are never stored or logged.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct DraftFieldIdentity {
    pid: i32,
    window_identity: String,
    field_identity: String,
    frame: [u64; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DraftFingerprint {
    hash_a: u64,
    hash_b: u64,
    chars: usize,
}

impl DraftFingerprint {
    fn text(text: &str) -> Self {
        Self {
            hash_a: stable_hash(text.as_bytes(), 0xcbf29ce484222325),
            hash_b: stable_hash(text.as_bytes(), 0x84222325cbf29ce4),
            chars: text.chars().count(),
        }
    }
}

fn stable_hash(bytes: &[u8], seed: u64) -> u64 {
    let mut hash = seed;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn rect_key(rect: NSRect) -> Option<[u64; 4]> {
    let values = [
        rect.origin.x,
        rect.origin.y,
        rect.size.width,
        rect.size.height,
    ];
    values
        .iter()
        .all(|value| value.is_finite())
        .then(|| values.map(|value| if value == 0. { 0 } else { value.to_bits() }))
}

#[derive(Clone, PartialEq, Eq)]
struct OwnedDraft {
    identity: DraftFieldIdentity,
    fingerprint: DraftFingerprint,
    last_touch: u64,
}

const DRAFT_LEDGER_CAPACITY: usize = 128;

struct DraftLedger {
    sequence: u64,
    entries: Vec<OwnedDraft>,
}

impl DraftLedger {
    fn new() -> Self {
        Self {
            sequence: 0,
            entries: Vec::new(),
        }
    }

    fn owner_direct(
        &mut self,
        identity: &DraftFieldIdentity,
        fingerprint: DraftFingerprint,
    ) -> bool {
        let position = self
            .entries
            .iter()
            .position(|entry| entry.identity == *identity && entry.fingerprint == fingerprint);
        let Some(position) = position else {
            return false;
        };
        self.sequence = self.sequence.wrapping_add(1);
        self.entries[position].last_touch = self.sequence;
        true
    }

    fn record(&mut self, identity: DraftFieldIdentity, fingerprint: DraftFingerprint) {
        self.sequence = self.sequence.wrapping_add(1);
        self.entries.retain(|entry| entry.identity != identity);
        self.entries.push(OwnedDraft {
            identity,
            fingerprint,
            last_touch: self.sequence,
        });
        if self.entries.len() > DRAFT_LEDGER_CAPACITY {
            let oldest = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.last_touch)
                .map(|(index, _)| index);
            if let Some(index) = oldest {
                self.entries.remove(index);
            }
        }
    }
}

fn draft_ledger() -> &'static Mutex<DraftLedger> {
    static LEDGER: OnceLock<Mutex<DraftLedger>> = OnceLock::new();
    LEDGER.get_or_init(|| Mutex::new(DraftLedger::new()))
}

fn ledger_owner(identity: &DraftFieldIdentity, value: &str) -> bool {
    let fingerprint = DraftFingerprint::text(value);
    draft_ledger()
        .lock()
        .is_ok_and(|mut ledger| ledger.owner_direct(identity, fingerprint))
}

pub(super) fn owned_identity(
    identity: Option<&DraftFieldIdentity>,
    value: &str,
) -> Option<DraftFieldIdentity> {
    identity
        .filter(|identity| !value.is_empty() && ledger_owner(identity, value))
        .cloned()
}

fn record_readback_for_identity(
    ledger: &mut DraftLedger,
    identity: Option<DraftFieldIdentity>,
    readback: &TextReadback,
) {
    if !readback.confirmed || !readback.exact_proven {
        return;
    }
    let Some(identity) = identity else {
        return;
    };
    let Some(value) = readback
        .exact_value
        .as_deref()
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    ledger.record(identity, DraftFingerprint::text(value));
}

/// Register draft ownership only from the actual AXValue read back after a
/// confirmed write. The identity is rebuilt from the exact node and frame
/// returned by that readback, so a rich editor that replaces its AX node can
/// still be safely replaced later while a stale or requested identity cannot.
pub(super) unsafe fn record_owned_readback(
    pid: i32,
    window: Option<&Owned>,
    window_frame: NSRect,
    readback: &TextReadback,
) {
    if !readback.confirmed || !readback.exact_proven {
        return;
    }
    let Some(node) = readback.exact_node.as_ref() else {
        return;
    };
    let Some(frame) = readback.exact_frame else {
        return;
    };
    if pilot::frame_of(node.0) != Some(frame)
        || !ax_text_role(&string(node.0, "AXRole"))
        || observe::protected(node.0)
    {
        return;
    }
    let identity = draft_field_identity(pid, window, window_frame, node, frame);
    if let Ok(mut ledger) = draft_ledger().lock() {
        record_readback_for_identity(&mut ledger, identity, readback);
    }
}

fn identity_part(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push('=');
    out.push_str(&value.len().to_string());
    out.push(':');
    out.push_str(value);
    out.push(';');
}

unsafe fn element_identity(node: Obj) -> String {
    let attrs = [
        "AXRole",
        "AXSubrole",
        "AXIdentifier",
        "AXTitle",
        "AXDescription",
        "AXPlaceholderValue",
        "AXHelp",
    ];
    let mut out = String::new();
    for key in attrs {
        identity_part(&mut out, key, &string(node, key));
    }
    out
}

/// Build a conservative ownership key for one editable field. Missing geometry
/// or a missing AX window makes the key unavailable, so that write can never
/// inherit ownership from another window or process.
pub(super) unsafe fn draft_field_identity(
    pid: i32,
    window: Option<&Owned>,
    window_frame: NSRect,
    node: &Owned,
    node_frame: NSRect,
) -> Option<DraftFieldIdentity> {
    let window = window?;
    let frame = rect_key(node_frame)?;
    if pid <= 0 || rect_key(window_frame).is_none() {
        return None;
    }
    let mut window_identity = element_identity(window.0);
    identity_part(
        &mut window_identity,
        "frame",
        &format!("{:?}", rect_key(window_frame)?),
    );
    let mut field_identity = element_identity(node.0);
    identity_part(&mut field_identity, "frame", &format!("{frame:?}"));
    Some(DraftFieldIdentity {
        pid,
        window_identity,
        field_identity,
        frame,
    })
}

unsafe fn populate_readback_context(
    readback: &mut TextReadback,
    pid: i32,
    app: Obj,
    window: Option<&Owned>,
    window_frame: NSRect,
    focus_target: &Owned,
    expected: &str,
) {
    let front = active();
    readback.app_foreground = front == pid || front == std::process::id() as i32;
    // Without an AX window there is no independent window/frame evidence.
    // Keep this false instead of treating the focused field or a raw node as
    // a window; exact focus-value confirmation can still succeed below.
    readback.window_unchanged = window.is_some_and(|window| {
        let current = current_window(app).ok().flatten();
        readback.app_foreground
            && current
                .as_ref()
                .is_some_and(|current| CFEqual(current.0, window.0))
            && pilot::frame_of(window.0) == Some(window_frame)
    });
    let focus = attr(app, "AXFocusedUIElement");
    readback.focus_present = focus.is_some();
    readback.focus_role = focus
        .as_ref()
        .map(|node| string(node.0, "AXRole"))
        .unwrap_or_default();
    readback.focus_protected = focus.as_ref().is_some_and(|node| {
        string(node.0, "AXSubrole") == "AXSecureTextField"
            || boolean(node.0, "AXProtectedContent") == Some(true)
    });
    readback.focus_value_exact = focus.as_ref().is_some_and(|node| {
        !readback.focus_protected
            && ax_text_role(&readback.focus_role)
            && boolean(node.0, "AXEnabled") != Some(false)
            && string_value(node.0, "AXValue")
                .as_deref()
                .is_some_and(|actual| {
                    text_content_match(expected, actual, readback.focus_role == "AXTextArea").0
                })
            && CFEqual(focus_target.0, node.0)
    });
}

/// Success diagnostics for the direct original-node readback. No full-window
/// scan is performed, but the recorded metadata still distinguishes app,
/// window, focus, protection and exact-value evidence without logging text.
pub(super) unsafe fn original_exact_readback(
    pid: i32,
    app: Obj,
    window: Option<&Owned>,
    window_frame: NSRect,
    focus_target: &Owned,
    expected: &str,
) -> TextReadback {
    let original_value = string_value(focus_target.0, "AXValue").unwrap_or_default();
    let original_newline_adjusted = ax_text_role(&string(focus_target.0, "AXRole"))
        && newline_adjusted(expected, &original_value);
    let mut readback = TextReadback {
        original_state: if original_newline_adjusted {
            OriginalTextState::Equivalent
        } else {
            OriginalTextState::Exact
        },
        focus_present: false,
        focus_role: String::new(),
        focus_protected: false,
        focus_value_exact: false,
        app_foreground: false,
        window_unchanged: false,
        scan_attempted: false,
        scan_complete: false,
        scan_truncated: false,
        protected_seen: false,
        nodes: 0,
        exact_matches: 1,
        newline_adjusted: original_newline_adjusted,
        confirmed: true,
        exact_value: Some(original_value),
        exact_node: Some(Owned(CFRetain(focus_target.0))),
        exact_frame: pilot::frame_of(focus_target.0),
        exact_proven: true,
    };
    populate_readback_context(
        &mut readback,
        pid,
        app,
        window,
        window_frame,
        focus_target,
        expected,
    );
    readback
}

/// Shared, read-only confirmation path used by both the named-field AX writer
/// and the screen pilot. Fast original/focused readback stays first; a bounded
/// same-window scan catches rich editors that replace their focused node after
/// accepting a long write. Any uncertainty remains a failure for the caller.
pub(super) unsafe fn confirm_written_text(
    pid: i32,
    app: Obj,
    window: Option<&Owned>,
    window_frame: NSRect,
    focus_target: &Owned,
    original: Obj,
    expected: &str,
    cancel: &Cancel,
) -> Result<TextReadback, String> {
    cancel.check()?;
    let original_value = string_value(original, "AXValue").unwrap_or_default();
    let original_role = string(original, "AXRole");
    let original_newline_adjusted =
        ax_text_role(&original_role) && newline_adjusted(expected, &original_value);
    let original_state = if original_newline_adjusted {
        OriginalTextState::Equivalent
    } else if original_value == expected {
        OriginalTextState::Exact
    } else if original_value.is_empty() {
        OriginalTextState::Empty
    } else {
        OriginalTextState::Other
    };
    let mut readback = TextReadback {
        original_state,
        focus_present: false,
        focus_role: String::new(),
        focus_protected: false,
        focus_value_exact: false,
        app_foreground: false,
        window_unchanged: false,
        scan_attempted: false,
        scan_complete: false,
        scan_truncated: false,
        protected_seen: false,
        nodes: 0,
        exact_matches: usize::from(
            text_content_match(expected, &original_value, original_role == "AXTextArea").0,
        ),
        newline_adjusted: original_newline_adjusted,
        confirmed: text_content_match(expected, &original_value, original_role == "AXTextArea").0,
        exact_value: None,
        exact_node: None,
        exact_frame: None,
        exact_proven: false,
    };
    if readback.confirmed {
        readback.exact_value = Some(original_value.clone());
        readback.exact_node = Some(Owned(CFRetain(original)));
        readback.exact_frame = pilot::frame_of(original);
        readback.exact_proven = true;
    }
    populate_readback_context(
        &mut readback,
        pid,
        app,
        window,
        window_frame,
        focus_target,
        expected,
    );
    if readback.confirmed {
        return Ok(readback);
    }
    if readback.focus_value_exact {
        readback.exact_matches = 1;
        readback.confirmed = true;
        if let Some(focus) = attr(app, "AXFocusedUIElement") {
            readback.exact_value = string_value(focus.0, "AXValue");
            readback.exact_frame = pilot::frame_of(focus.0);
            readback.exact_node = Some(focus);
            readback.exact_proven = true;
        }
        return Ok(readback);
    }
    // A replacement-node scan is only safe when an actual AX window is known
    // and unchanged. Never turn an arbitrary node into a scan root.
    let Some(window) = window.filter(|_| readback.window_unchanged) else {
        return Ok(readback);
    };
    let scan = replacement_window_readback(pid, app, window, window_frame, cancel)?;
    readback.scan_attempted = true;
    readback.scan_complete = scan.complete;
    readback.scan_truncated = !scan.complete;
    readback.protected_seen = scan.protected_seen;
    readback.nodes = scan.nodes;
    let current_focus = attr(app, "AXFocusedUIElement");
    let original_owned = Owned(CFRetain(original));
    let matched = window_content_matches(
        expected,
        &scan,
        WindowMatchProvenance {
            original: Some(NodeToken::Ax(&original_owned)),
            original_frame: pilot::frame_of(original),
            original_role: &original_role,
            target_focus: Some(NodeToken::Ax(focus_target)),
            current_focus: current_focus.as_ref().map(NodeToken::Ax),
        },
    );
    readback.exact_matches = matched.matches;
    readback.newline_adjusted |= matched.adjusted;
    readback.app_foreground &= scan.app_foreground;
    readback.window_unchanged &= scan.window_unchanged;
    readback.confirmed = window_context_valid(&scan) && matched.target_confirmed;
    if readback.confirmed {
        readback.exact_value = matched.value;
        readback.exact_node = matched.node;
        readback.exact_frame = matched.frame;
        readback.exact_proven = true;
    }
    Ok(readback)
}

pub(super) fn record_text_readback(phase: &'static str, readback: &TextReadback) {
    let timing = crate::performance::Span::new("text_readback");
    timing.record(phase, readback_metrics(readback));
}

pub(super) fn readback_metrics(readback: &TextReadback) -> serde_json::Value {
    serde_json::json!({
        "original": match readback.original_state {
            OriginalTextState::Exact => "exact",
            OriginalTextState::Equivalent => "equivalent_newlines",
            OriginalTextState::Empty => "empty",
            OriginalTextState::Other => "other",
        },
        "focus_present": readback.focus_present,
        "focus_role": readback.focus_role,
        "focus_protected": readback.focus_protected,
        "focus_value_exact": readback.focus_value_exact,
        "app_foreground": readback.app_foreground,
        "window_unchanged": readback.window_unchanged,
        "scan_attempted": readback.scan_attempted,
        "scan_complete": readback.scan_complete,
        "scan_truncated": readback.scan_truncated,
        "protected_seen": readback.protected_seen,
        "nodes": readback.nodes,
        "exact_matches": readback.exact_matches,
        "newline_adjusted": readback.newline_adjusted,
        "confirmed": readback.confirmed,
    })
}
pub(super) unsafe fn same_element(a: Option<&Owned>, b: Option<&Owned>) -> bool {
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
pub(super) fn text_role(role: &str) -> bool {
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
    wait_baseline: Option<observe::View>,
    wait_refreshed_at: Option<Instant>,
    wait_rechecked: bool,
    wait_incomplete: bool,
}
// One depth-first AX scan result: candidate targets with frames plus every
// named element seen, used for spatial (参照) resolution across roots.
struct Scan {
    candidates: Vec<(Owned, NSRect, NSRect)>,
    zones: Vec<Region>,
}

const AX_SCAN_NODE_LIMIT: usize = 5000;
const AX_SCAN_TIME_LIMIT: Duration = Duration::from_millis(4500);
const AX_LOOKUP_RETRY_BUDGET: Duration = Duration::from_millis(1500);
const AX_LOOKUP_RETRY_INTERVAL: Duration = Duration::from_millis(80);
// `ui_wait` owns its polling loop. Each probe gets one bounded traversal, not
// the full action lookup budget and not a fresh 2.2-second settling scan.
const WAIT_SCAN_NODE_LIMIT: usize = 3200;
const WAIT_SCAN_TIME_LIMIT: Duration = Duration::from_millis(900);
const WAIT_BASELINE_TTL: Duration = Duration::from_millis(1000);

// A complete-window inventory used when an operation needs a unique safe
// editor rather than a named control. It must use the same budget as normal
// view observation: a 1360-node/420ms cutoff silently rejects real Electron
// and browser windows while making smaller windows look falsely unique.
const FULL_WINDOW_SCAN_NODE_LIMIT: usize = 2600;
const FULL_WINDOW_SCAN_TIME_LIMIT: Duration = Duration::from_millis(850);
const FULL_WINDOW_RETRY_BUDGET: Duration = Duration::from_millis(1800);
const FULL_WINDOW_POLL_INTERVAL: Duration = Duration::from_millis(90);
const OBSERVATION_INCOMPLETE: &str = "[BLOCKED_OBSERVATION_INCOMPLETE] 窗口观察未在预算内完整稳定，无法确认目标；这只表示观察不完整，不表示控件不存在。不得据此进行坐标猜测；可按工具提示进行一次受护栏约束的视觉恢复。";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanAdmission {
    Visit,
    Duplicate,
}

// A single lookup can walk the focused window and several menu roots. Keep
// the visited-node set and both limits shared so a menu-heavy app cannot make
// every root spend a fresh full scan budget.
struct ScanBudget {
    // CFHash is not collision-free. Keep every retained element in a bucket
    // and require CFEqual before treating a node as already visited; otherwise
    // two distinct controls with equal hashes can silently disappear from a
    // lookup and make a unique target look missing or falsely unique.
    seen: HashMap<usize, Vec<Owned>>,
    nodes: usize,
    roots: usize,
    attempts: usize,
    started: Instant,
    limit: usize,
    max_duration: Duration,
}

impl ScanBudget {
    fn new() -> Self {
        Self {
            seen: HashMap::new(),
            nodes: 0,
            roots: 0,
            attempts: 0,
            started: Instant::now(),
            limit: AX_SCAN_NODE_LIMIT,
            max_duration: AX_SCAN_TIME_LIMIT,
        }
    }

    fn for_wait() -> Self {
        Self {
            seen: HashMap::new(),
            nodes: 0,
            roots: 0,
            attempts: 0,
            started: Instant::now(),
            limit: WAIT_SCAN_NODE_LIMIT,
            max_duration: WAIT_SCAN_TIME_LIMIT,
        }
    }

    // A lazy AX tree may answer an early scan with a partial/missing subtree.
    // Re-scanning must not reuse the previous attempt's visited set, otherwise
    // every node would be discarded as a duplicate. The cumulative node/root
    // budget and deadline remain shared across all attempts.
    fn begin_attempt(&mut self) {
        self.seen.clear();
        self.attempts += 1;
    }

    unsafe fn admit_node(&mut self, node: Obj) -> Result<ScanAdmission, String> {
        let key = CFHash(node);
        if self.started.elapsed() >= self.max_duration {
            return Err(OBSERVATION_INCOMPLETE.into());
        }
        if self
            .seen
            .get(&key)
            .is_some_and(|bucket| bucket.iter().any(|seen| CFEqual(seen.0, node)))
        {
            return Ok(ScanAdmission::Duplicate);
        }
        if self.nodes >= self.limit {
            return Err(OBSERVATION_INCOMPLETE.into());
        }
        self.seen
            .entry(key)
            .or_default()
            .push(Owned(CFRetain(node)));
        self.nodes += 1;
        Ok(ScanAdmission::Visit)
    }

    fn admit_at(&mut self, key: usize, elapsed: Duration) -> Result<ScanAdmission, String> {
        if elapsed >= self.max_duration {
            return Err(OBSERVATION_INCOMPLETE.into());
        }
        // Structurally equal synthetic keys model CFHash collisions that are
        // equal only in hash value; real scanning always uses admit_node and
        // requires CFEqual before suppressing a node.
        if self.seen.contains_key(&key) {
            return Ok(ScanAdmission::Duplicate);
        }
        if self.nodes >= self.limit {
            return Err(OBSERVATION_INCOMPLETE.into());
        }
        self.seen.insert(key, Vec::new());
        self.nodes += 1;
        Ok(ScanAdmission::Visit)
    }

    fn remaining_nodes(&self) -> usize {
        self.limit.saturating_sub(self.nodes)
    }

    fn unique_nodes(&self) -> usize {
        self.seen.values().map(Vec::len).sum()
    }
}

fn observation_incomplete(error: &str) -> bool {
    error.lines().next().is_some_and(|line| {
        line.trim_start()
            .starts_with("[BLOCKED_OBSERVATION_INCOMPLETE]")
    })
}

fn provisional_wait_error(error: &str) -> bool {
    if observation_incomplete(error) {
        // ui_wait polls until its own deadline. Keep an incomplete scan
        // provisional so task::observe can report the explicit blocked
        // boundary instead of pretending a sparse tree proves absence.
        return true;
    }
    error.lines().next().is_some_and(|line| {
        line.contains("目标窗口发生变化")
            || line.contains("观察期间窗口或焦点改变")
            || line.contains("窗口已变化")
    })
}

/// One complete window inventory. Every visited AX node is retained as part
/// of the evidence, including disabled and protected nodes: skipping them
/// would make two incomplete snapshots look artificially identical and could
/// turn a second editor into a false unique target.
struct WindowNodeEvidence {
    node: Owned,
    role: String,
    frame: Option<NSRect>,
    enabled: Option<bool>,
    protected: bool,
    hidden: bool,
    visible: Option<bool>,
    direct_write: bool,
    value: Option<String>,
    children: usize,
}

impl WindowNodeEvidence {
    unsafe fn same_as(&self, other: &Self) -> bool {
        CFEqual(self.node.0, other.node.0)
            && self.role == other.role
            && self.frame == other.frame
            && self.enabled == other.enabled
            && self.protected == other.protected
            && self.hidden == other.hidden
            && self.visible == other.visible
            && self.direct_write == other.direct_write
            && self.value == other.value
            && self.children == other.children
    }
}

struct WindowTextNode {
    node: Owned,
    frame: NSRect,
    role: String,
    value: String,
    enabled: Option<bool>,
    protected: bool,
    direct_write: bool,
    identity: Option<DraftFieldIdentity>,
}

struct FullWindowScan {
    nodes: usize,
    protected: bool,
    evidence: Vec<WindowNodeEvidence>,
    text_nodes: Vec<WindowTextNode>,
}

impl FullWindowScan {
    unsafe fn same_as(&self, other: &Self) -> bool {
        self.nodes == other.nodes
            && self.protected == other.protected
            && self.evidence.len() == other.evidence.len()
            && self.text_nodes.len() == other.text_nodes.len()
            && self
                .evidence
                .iter()
                .zip(&other.evidence)
                .all(|(a, b)| a.same_as(b))
            && self.text_nodes.iter().zip(&other.text_nodes).all(|(a, b)| {
                CFEqual(a.node.0, b.node.0)
                    && a.frame == b.frame
                    && a.role == b.role
                    && a.value == b.value
                    && a.enabled == b.enabled
                    && a.protected == b.protected
                    && a.direct_write == b.direct_write
                    && a.identity == b.identity
            })
    }
}

/// Take two complete, identical window inventories before accepting a
/// unique-editor decision. This mirrors observe::read: a transient lazy-AX
/// snapshot is never allowed to prove that one field is the only text input.
unsafe fn stable_window_inventory(
    pid: i32,
    app: Obj,
    window: &Owned,
    cancel: &Cancel,
) -> Result<FullWindowScan, String> {
    cancel.check()?;
    let window_frame = pilot::frame_of(window.0).ok_or("无法读取目标窗口位置")?;
    let started = Instant::now();
    let mut previous: Option<FullWindowScan> = None;
    loop {
        cancel.check()?;
        let scan = scan_window_once(pid, app, window, window_frame, cancel)?;
        if scan.nodes < FULL_WINDOW_SCAN_NODE_LIMIT
            && previous
                .as_ref()
                .is_some_and(|prior| unsafe { prior.same_as(&scan) })
        {
            return Ok(scan);
        }
        previous = Some(scan);
        if started.elapsed() >= FULL_WINDOW_RETRY_BUDGET {
            return Err(OBSERVATION_INCOMPLETE.into());
        }
        let pause = FULL_WINDOW_POLL_INTERVAL
            .min(FULL_WINDOW_RETRY_BUDGET.saturating_sub(started.elapsed()));
        if !pause.is_zero() {
            std::thread::sleep(pause);
        }
    }
}

unsafe fn scan_window_once(
    pid: i32,
    app: Obj,
    window: &Owned,
    window_frame: NSRect,
    cancel: &Cancel,
) -> Result<FullWindowScan, String> {
    let current = current_window(app).ok().flatten();
    if !current
        .as_ref()
        .is_some_and(|current| CFEqual(current.0, window.0))
        || pilot::frame_of(window.0) != Some(window_frame)
    {
        return Err("扫描期间窗口已变化".into());
    }
    let mut queue = VecDeque::from([Owned(CFRetain(window.0))]);
    let mut visited = HashMap::new();
    let mut nodes = 0usize;
    let mut protected = false;
    let mut evidence = Vec::new();
    let mut text_nodes = Vec::new();
    let started = Instant::now();
    while let Some(node) = queue.pop_front() {
        cancel.check()?;
        if nodes >= FULL_WINDOW_SCAN_NODE_LIMIT || started.elapsed() >= FULL_WINDOW_SCAN_TIME_LIMIT
        {
            return Err(OBSERVATION_INCOMPLETE.into());
        }
        let key = CFHash(node.0);
        if visited
            .get(&key)
            .is_some_and(|bucket: &Vec<Owned>| bucket.iter().any(|seen| CFEqual(seen.0, node.0)))
        {
            continue;
        }
        visited
            .entry(key)
            .or_insert_with(Vec::new)
            .push(Owned(CFRetain(node.0)));
        nodes += 1;
        let role = string(node.0, "AXRole");
        let frame = pilot::frame_of(node.0);
        let enabled = boolean(node.0, "AXEnabled");
        let hidden = boolean(node.0, "AXHidden") == Some(true);
        let visible = boolean(node.0, "AXVisible");
        let node_protected = observe::protected(node.0);
        let direct_write = ax_value_directly_writable(node.0);
        if node_protected {
            protected = true;
        }
        let mut value = None;
        if text_role(&role) {
            value = Some(
                string_value(node.0, "AXValue")
                    .ok_or("无法读取文本字段的完整值，无法确认唯一编辑区")?,
            );
        }
        let children = match attr(node.0, "AXChildren") {
            None => None,
            Some(children) if CFGetTypeID(children.0) == CFArrayGetTypeID() => Some(children),
            Some(_) => return Err("窗口子节点属性格式异常，无法确认唯一编辑区".into()),
        };
        let child_count = children
            .as_ref()
            .map(|children| unsafe { msg_send![children.0, count] })
            .unwrap_or(0);
        evidence.push(WindowNodeEvidence {
            node: Owned(CFRetain(node.0)),
            role: role.clone(),
            frame,
            enabled,
            protected: node_protected,
            hidden,
            visible,
            direct_write,
            value: value.clone(),
            children: child_count,
        });
        if text_role(&role) {
            if !hidden && visible != Some(false) {
                let identity = frame.and_then(|node_frame| {
                    draft_field_identity(pid, Some(window), window_frame, &node, node_frame)
                });
                text_nodes.push(WindowTextNode {
                    identity,
                    node: Owned(CFRetain(node.0)),
                    frame: frame.unwrap_or_default(),
                    role,
                    value: value.unwrap_or_default(),
                    enabled,
                    protected: node_protected,
                    direct_write,
                });
            }
            continue;
        }
        if hidden || visible == Some(false) {
            continue;
        }
        if let Some(children) = children {
            let count: usize = msg_send![children.0, count];
            if count > FULL_WINDOW_SCAN_NODE_LIMIT.saturating_sub(nodes + queue.len()) {
                return Err(OBSERVATION_INCOMPLETE.into());
            }
            for i in 0..count {
                let child: Obj = msg_send![children.0, objectAtIndex:i];
                if !child.is_null() {
                    queue.push_back(Owned(CFRetain(child)));
                }
            }
        }
    }
    let current = current_window(app).ok().flatten();
    if !current
        .as_ref()
        .is_some_and(|current| CFEqual(current.0, window.0))
        || pilot::frame_of(window.0) != Some(window_frame)
    {
        return Err("扫描期间窗口已变化".into());
    }
    Ok(FullWindowScan {
        nodes,
        protected,
        evidence,
        text_nodes,
    })
}

// Roots that may contain open menus, which live outside the focused window:
// every app window (the popup itself may be listed), menu bars, AXMenu
// children of the application element and AXShownMenu handles collected from
// buttons while scanning.
unsafe fn menu_roots(app: Obj, main: Obj, shown: Vec<Owned>) -> Vec<Owned> {
    let mut roots: Vec<Owned> = Vec::new();
    let mut keep = |r: Owned| {
        if !r.0.is_null() && !CFEqual(r.0, main) && !roots.iter().any(|x| CFEqual(x.0, r.0)) {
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
            wait_baseline: None,
            wait_refreshed_at: None,
            wait_rechecked: false,
            wait_incomplete: false,
        }
    }

    fn clear_wait_cache(&mut self) {
        self.wait_baseline = None;
        self.wait_refreshed_at = None;
        self.wait_rechecked = false;
        self.wait_incomplete = false;
    }

    unsafe fn lookup(
        &self,
        step: &Step,
        cancel: &Cancel,
    ) -> Result<Option<(Target, Bounds)>, String> {
        let timing = crate::performance::Span::new("ax_lookup");
        let mut budget = ScanBudget::new();
        let mut expected_window: Option<Owned> = None;
        let result = loop {
            cancel.check()?;
            // Retrying must never follow the user into another app. WaLi's own
            // process is allowed because its overlay can briefly own focus.
            let front = active();
            if front != self.pid && front != std::process::id() as i32 {
                break Err("目标应用已离开前台，取消查找".into());
            }
            budget.begin_attempt();
            match self.lookup_inner(step, cancel, &mut budget, &mut expected_window)? {
                Some(hit) => break Ok(Some(hit)),
                None => {
                    if budget.started.elapsed() >= AX_LOOKUP_RETRY_BUDGET
                        || budget.started.elapsed() >= budget.max_duration
                    {
                        break Ok(None);
                    }
                    cancel.check()?;
                    std::thread::sleep(AX_LOOKUP_RETRY_INTERVAL);
                    cancel.check()?;
                }
            }
        };
        timing.record(
            "end",
            serde_json::json!({
                "nodes":budget.nodes,
                "roots":budget.roots,
                "unique":budget.unique_nodes(),
                "attempts":budget.attempts
            }),
        );
        result
    }

    // One bounded AX lookup without its own retry loop. `ui_wait` owns the
    // polling cadence and must not stack a 1.5-second retry inside every
    // 65-millisecond wait probe.
    unsafe fn lookup_once(
        &self,
        step: &Step,
        cancel: &Cancel,
        budget: &mut ScanBudget,
        expected_window: &mut Option<Owned>,
    ) -> Result<Option<(Target, Bounds)>, String> {
        let timing = crate::performance::Span::new("ax_lookup");
        budget.begin_attempt();
        let result = self.lookup_inner(step, cancel, budget, expected_window);
        timing.record(
            "end",
            serde_json::json!({
                "nodes":budget.nodes,
                "roots":budget.roots,
                "unique":budget.unique_nodes(),
                "attempts":budget.attempts,
                "once":true
            }),
        );
        result
    }

    unsafe fn lookup_inner(
        &self,
        step: &Step,
        cancel: &Cancel,
        budget: &mut ScanBudget,
        expected_window: &mut Option<Owned>,
    ) -> Result<Option<(Target, Bounds)>, String> {
        if self.pid <= 0 || self.pid == std::process::id() as i32 {
            return Err("[BLOCKED_WINDOW_NOT_READY] 请先切换到目标应用，再唤起面板".into());
        }
        awaken_accessibility(self.pid);
        let ptr = AXUIElementCreateApplication(self.pid);
        if ptr.is_null() {
            return Err("[BLOCKED_APP_NOT_FOUND] 目标应用已退出".into());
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
                return Err("[BLOCKED_PERMISSION_AX] 请在系统设置 → 隐私与安全性 → 辅助功能中启用 WaLi-Skydive；若已开启仍未生效，请点电脑权限里的「重启应用」".into());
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
        if let Some(expected) = expected_window {
            if !CFEqual(expected.0, window.0) {
                return Err("查找期间目标窗口发生变化，已取消操作".into());
            }
        } else {
            *expected_window = Some(Owned(CFRetain(window.0)));
        }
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
        let mut scan = self.scan_root(
            &window, step, cancel, &label, anchor, spatial, &mut shown, budget,
        )?;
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
                    budget,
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
                .map(|&i| {
                    (
                        i,
                        (candidates[i].1.size.width * candidates[i].1.size.height) as i64,
                    )
                })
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
            // Generic input labels may resolve to the focused text element or
            // the window's single safe text editor. A concrete label that
            // failed lookup stays a miss so we never target an unrelated field.
            if step.op == Op::Type && allows_document_fallback(&step.label) {
                if let Some(hit) = self.document_target(&app, &window, step, cancel)? {
                    return Ok(Some(hit));
                }
            }
            return Ok(None);
        };
        // The window that actually contained the target: a menu item found in
        // a popup keeps that popup as its window, so hit() agrees later.
        let window = root;
        Self::finish_target(self.pid, &app, window, node, frame, step)
    }

    // Resolve a generic input request to a unique safe text target. The scan
    // is complete and stable, and rejects duplicate or hidden controls rather
    // than guessing the first editable node in the window.
    unsafe fn document_target(
        &self,
        app: &Owned,
        window: &Owned,
        step: &Step,
        cancel: &Cancel,
    ) -> Result<Option<(Target, Bounds)>, String> {
        let scan = stable_window_inventory(self.pid, app.0, window, cancel)?;
        if scan.protected {
            return Err("窗口中发现受保护字段，拒绝自动填写".into());
        }
        let [candidate] = scan.text_nodes.as_slice() else {
            return if scan.text_nodes.is_empty() {
                Ok(None)
            } else {
                Err(format!(
                    "窗口中有 {} 个文本编辑区，无法确认唯一目标",
                    scan.text_nodes.len()
                ))
            };
        };
        Self::finish_target(
            self.pid,
            app,
            Owned(CFRetain(window.0)),
            Owned(CFRetain(candidate.node.0)),
            candidate.frame,
            step,
        )
    }

    // Shared tail of lookup(): validate the node for the step's operation and
    // assemble the Target plus its bounds.
    unsafe fn finish_target(
        pid: i32,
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
            if AXUIElementIsAttributeSettable(node.0, Retained::as_ptr(&key) as Obj, &mut writeable)
                == 0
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
            let role = string(node.0, "AXRole");
            let key = ns("AXValue");
            let mut settable = 0;
            let enabled = boolean(node.0, "AXEnabled");
            let rc = AXUIElementIsAttributeSettable(
                node.0,
                Retained::as_ptr(&key) as Obj,
                &mut settable,
            );
            let direct_write = rc == 0 && settable != 0;
            let value = string_value(node.0, "AXValue");
            let text = step.text.as_deref().ok_or("缺少要填写的文字")?;
            let window_frame = pilot::frame_of(window.0).ok_or("无法读取目标窗口位置")?;
            let identity = draft_field_identity(pid, Some(&window), window_frame, &node, frame);
            let owned = identity
                .as_ref()
                .zip(value.as_deref())
                .is_some_and(|(identity, value)| ledger_owner(identity, value));
            let plan = write_plan_for_owner(
                &role,
                enabled,
                observe::protected(node.0),
                direct_write,
                value.as_deref(),
                text,
                owned,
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
            let value = value.ok_or("无法读取字段，已停止")?;
            Some(Field {
                focus: attr(app.0, "AXFocusedUIElement"),
                app: Owned(CFRetain(app.0)),
                value,
                frame,
                direct_write,
                identity,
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
        budget: &mut ScanBudget,
    ) -> Result<Scan, String> {
        budget.roots += 1;
        let mut nodes = vec![Owned(CFRetain(root.0))];
        let mut candidates = Vec::new();
        let mut zones = Vec::new();
        while let Some(node) = nodes.pop() {
            cancel.check()?;
            match budget.admit_node(node.0)? {
                ScanAdmission::Duplicate => continue,
                ScanAdmission::Visit => {}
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
                Op::Type => ax_text_role(&role),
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
                    ax_text_role(&role)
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
                if count > budget.remaining_nodes().saturating_sub(nodes.len()) {
                    return Err(OBSERVATION_INCOMPLETE.into());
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
                if nodes.len() >= budget.remaining_nodes() {
                    return Err(OBSERVATION_INCOMPLETE.into());
                }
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
        self.clear_wait_cache();
        let (tx, rx) = mpsc::channel();
        let before = video::FRAMES.load(Ordering::Relaxed);
        cancel.check()?;
        self.tx
            .send(Event::Switch(
                self.id,
                cancel.clone(),
                name.into(),
                launch,
                baidu_query,
                tx,
            ))
            .map_err(|_| "界面已退出")?;
        // Main thread enforces the activation deadline and drops the reply on takeover.
        let pid = rx.recv().map_err(|_| "已取消切换")??;
        if pid != self.pid {
            self.after = before
        }
        self.pid = pid;
        self.clear_wait_cache();
        cancel.check()
    }
}
impl Desktop for Ax {
    type Target = Target;
    fn wait_probe(
        &mut self,
        step: &Step,
        cancel: &Cancel,
    ) -> Result<WaitProbe<Self::Target>, String> {
        let front = unsafe { active() };
        if front != self.pid && front != std::process::id() as i32 {
            self.clear_wait_cache();
            return Err("目标应用已离开前台".into());
        }

        let probe_timing = crate::performance::Span::new("ui_wait_probe");
        let refresh_due = self
            .wait_refreshed_at
            .is_none_or(|refreshed| refreshed.elapsed() >= WAIT_BASELINE_TTL);
        let baseline = if refresh_due {
            self.clear_wait_cache();
            // Record after the bounded scan returns. Recording before it made
            // every ~900 ms scan look immediately stale and caused repeated
            // full traversals during a single ui_wait call.
            let view = observe::read(self.pid, cancel, true);
            self.wait_refreshed_at = Some(Instant::now());
            let view = match view {
                Ok(view) => view,
                Err(error) if provisional_wait_error(&error) => {
                    // An incomplete scan is still the result of this refresh
                    // window. Keep it provisional until the TTL expires rather
                    // than falling into baseline=None on the next poll and
                    // surfacing an immediate failure.
                    if observation_incomplete(&error) {
                        self.wait_incomplete = true;
                    }
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"provisional",
                            "phase_error":true,
                            "rechecked":false,
                            "structure_matches":false
                        }),
                    );
                    return Ok(WaitProbe::AbsentProvisional);
                }
                Err(error) => {
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"error",
                            "phase_error":true,
                            "rechecked":false,
                            "structure_matches":false
                        }),
                    );
                    return Err(error);
                }
            };
            if view.sparse || view.partial || !view.is_action_ready() {
                probe_timing.record(
                    "end",
                    serde_json::json!({
                        "result":"incomplete",
                        "sparse":view.sparse,
                        "partial":view.partial,
                        "ready":view.is_action_ready(),
                        "nodes":view.nodes,
                        "controls":view.controls_count,
                        "semantic_nodes":view.semantic_count,
                        "rechecked":false,
                        "structure_matches":false
                    }),
                );
                // A settled-but-semantically-empty or partial structure is
                // not evidence that a requested control is absent. Stop the
                // wait with the explicit observation boundary instead of
                // returning AbsentSettled. Keep the poll provisional and
                // re-scan after the bounded TTL so a lazy AX tree can recover.
                self.wait_incomplete = true;
                self.wait_refreshed_at = Some(Instant::now());
                return Ok(WaitProbe::AbsentProvisional);
            }
            self.wait_incomplete = false;
            self.wait_baseline = Some(view.clone_for_retry());
            view
        } else {
            // A previous refresh was incomplete. Keep that provisional result
            // until the bounded refresh interval expires instead of stacking
            // another full settling scan into the wait loop.
            if self.wait_incomplete {
                return Ok(WaitProbe::AbsentProvisional);
            }
            self.wait_baseline
                .as_ref()
                .map(observe::View::clone_for_retry)
                .ok_or_else(|| OBSERVATION_INCOMPLETE.to_owned())?
        };

        let mut budget = ScanBudget::for_wait();
        let mut expected_window = None;
        let lookup = unsafe { self.lookup_once(step, cancel, &mut budget, &mut expected_window) };
        match lookup {
            Ok(Some(hit)) => {
                let front = unsafe { active() };
                if front != self.pid && front != std::process::id() as i32 {
                    self.clear_wait_cache();
                    return Err("目标应用已离开前台".into());
                }
                let current_window = objc2::rc::autoreleasepool(|_| unsafe {
                    let (_, window) = pilot::target(self.pid)?;
                    Ok::<_, String>(window)
                })?;
                let target_in_current_window = unsafe { CFEqual(hit.0.window.0, current_window.0) };
                if !target_in_current_window || !baseline.window_matches(&current_window) {
                    self.clear_wait_cache();
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"provisional",
                            "window_changed":true,
                            "nodes":baseline.nodes,
                            "controls":baseline.controls_count,
                            "semantic_nodes":baseline.semantic_count,
                            "rechecked":false,
                            "structure_matches":false
                        }),
                    );
                    return Ok(WaitProbe::AbsentProvisional);
                }
                // A bound lookup can race a window/focus rebuild. Do not hand
                // out coordinates unless the complete action-ready structure
                // still matches the baseline that justified the wait.
                let structure_matches = match baseline.structure_matches(
                    self.pid,
                    baseline.fingerprint(),
                    true,
                    cancel,
                ) {
                    Ok(matches) => matches,
                    Err(error) if provisional_wait_error(&error) => false,
                    Err(error) => {
                        self.clear_wait_cache();
                        return Err(error);
                    }
                };
                if !structure_matches {
                    self.clear_wait_cache();
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"provisional",
                            "structure_changed":true,
                            "nodes":baseline.nodes,
                            "controls":baseline.controls_count,
                            "semantic_nodes":baseline.semantic_count,
                            "rechecked":true,
                            "structure_matches":false
                        }),
                    );
                    return Ok(WaitProbe::AbsentProvisional);
                }
                probe_timing.record(
                    "end",
                    serde_json::json!({
                        "result":"found",
                        "sparse":false,
                        "partial":false,
                        "ready":true,
                        "nodes":baseline.nodes,
                        "controls":baseline.controls_count,
                        "semantic_nodes":baseline.semantic_count,
                        "rechecked":true,
                        "structure_matches":structure_matches
                    }),
                );
                self.clear_wait_cache();
                Ok(WaitProbe::Found(hit.0, hit.1))
            }
            Err(error) if provisional_wait_error(&error) => {
                self.clear_wait_cache();
                probe_timing.record(
                    "end",
                    serde_json::json!({
                        "result":"provisional",
                        "phase_error":true,
                        "rechecked":false,
                        "structure_matches":false
                    }),
                );
                Ok(WaitProbe::AbsentProvisional)
            }
            Err(error) => {
                self.clear_wait_cache();
                probe_timing.record(
                    "end",
                    serde_json::json!({
                        "result":"error",
                        "phase_error":true,
                        "rechecked":false,
                        "structure_matches":false
                    }),
                );
                Err(error)
            }
            Ok(None) => {
                if self.wait_rechecked {
                    self.clear_wait_cache();
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"absent_provisional",
                            "rechecked":true,
                            "structure_matches":false
                        }),
                    );
                    return Ok(WaitProbe::AbsentProvisional);
                }
                self.wait_rechecked = true;
                let unchanged = match baseline.still_matches(self.pid, true, cancel) {
                    Ok(unchanged) => unchanged,
                    Err(error) if provisional_wait_error(&error) => false,
                    Err(error) => {
                        self.clear_wait_cache();
                        return Err(error);
                    }
                };
                if unchanged {
                    // The target was absent both in the bounded lookup and in
                    // a fresh complete structure check matching an action-ready
                    // baseline at the same window and focus.
                    self.clear_wait_cache();
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"absent_settled",
                            "sparse":false,
                            "partial":false,
                            "ready":true,
                            "nodes":baseline.nodes,
                            "controls":baseline.controls_count,
                            "semantic_nodes":baseline.semantic_count,
                            "rechecked":true,
                            "structure_matches":true
                        }),
                    );
                    Ok(WaitProbe::AbsentSettled)
                } else {
                    self.clear_wait_cache();
                    probe_timing.record(
                        "end",
                        serde_json::json!({
                            "result":"absent_provisional",
                            "nodes":baseline.nodes,
                            "controls":baseline.controls_count,
                            "semantic_nodes":baseline.semantic_count,
                            "rechecked":true,
                            "structure_matches":false
                        }),
                    );
                    Ok(WaitProbe::AbsentProvisional)
                }
            }
        }
    }
    fn scroll(&mut self, lines: i32, cancel: &Cancel) -> Result<(), String> {
        self.clear_wait_cache();
        // 本地直达滚动是用户明说的无破坏动作，pilot 层的确认自动批准；
        // 否则 15 秒无人应答失败后会升级到慢速看屏路径。
        let mut notify = |notice: Notice| {
            if let Notice::Confirm(_, _, tx, _) = notice {
                let _ = tx.send(());
            }
        };
        pilot::scroll_step(self.pid, self.screen, lines, cancel, None, &mut notify).map(|_| ())
    }
    fn switch(&mut self, name: &str, launch: bool, cancel: &Cancel) -> Result<(), String> {
        self.activate(name, launch, None, cancel)
    }
    fn baidu(&mut self, browser: &str, query: &str, cancel: &Cancel) -> Result<(), String> {
        self.activate(browser, true, Some(query.into()), cancel)
    }
    fn resource(&mut self, step: &Step, cancel: &Cancel) -> Result<String, String> {
        self.clear_wait_cache();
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
            .send(Event::Resource(self.id, cancel.clone(), resource, tx))
            .map_err(|_| "界面已退出")?;
        let result = rx.recv().map_err(|_| "已取消打开")?;
        self.pid = result.map_err(|e| {
            if created {
                format!("{summary}，但打开失败。{e}")
            } else {
                e
            }
        })?;
        self.clear_wait_cache();
        cancel.check()?;
        Ok(if created {
            format!("{summary} · 文本编辑已激活")
        } else {
            summary
        })
    }
    fn mark(&mut self, label: &str, cancel: &Cancel) -> Result<Bounds, String> {
        self.clear_wait_cache();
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
        self.clear_wait_cache();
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
                return pilot::cg_click(self.pid, at(now.frame), cancel);
            }
            // Chromium web checkboxes keep AXValue unreadable but writable —
            // set the wanted state directly. A blind AXPress toggle could
            // undo the user's desired state when the current one is unknown.
            if let Some(wanted) = now.set {
                let key = ns("AXValue");
                cancel.check()?;
                cancel.mark_dispatched();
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
                    None if web => {
                        return Err(
                            "应用已接受复选框设置但无法读回，请核对状态，避免重复点击".into()
                        );
                    }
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
                return pilot::cg_click(self.pid, at, cancel);
            }
            // Keep the replacement element alive for the whole press below.
            let inner = if string(node, "AXRole") != "AXMenuButton" {
                menu_button_descendant(node)
            } else {
                None
            };
            if let Some(i) = &inner {
                node = i.0;
            }
            cancel.check()?;
            cancel.mark_dispatched();
            let press_ok =
                AXUIElementPerformAction(node, Retained::as_ptr(&ns("AXPress")) as Obj) == 0;
            cancel.check()?;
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
            let window_frame =
                pilot::frame_of(now.window.0).ok_or("无法读取目标窗口位置，已取消填写")?;
            if matches!(
                plan,
                WritePlan::ReadonlyPaste | WritePlan::ReplaceOwnedPaste
            ) {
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
                pilot::replace_paste(self.pid, text, cancel)?;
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
            cancel.mark_dispatched();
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
                                        && same_element(
                                            field.focus.as_ref(),
                                            current.focus.as_ref(),
                                        )
                                })
                        }
                        Ok(None) => false,
                        Err(error) if error == "已取消" => return Err(error),
                        Err(_) => false,
                    };
                    last_identity_check = Instant::now();
                }
                // Re-check identity at the deadline before deciding whether
                // the one permitted paste fallback is still safe.
                if Instant::now() >= deadline {
                    let current = match self.lookup(step, cancel) {
                        Ok(Some((current, _))) => {
                            CFEqual(now.node.0, current.node.0)
                                && CFEqual(now.window.0, current.window.0)
                                && current.frame == now.frame
                                && current.field.as_ref().is_some_and(|current| {
                                    current.frame == field.frame
                                        && same_element(
                                            field.focus.as_ref(),
                                            current.focus.as_ref(),
                                        )
                                })
                        }
                        Ok(None) => false,
                        Err(error) if error == "已取消" => return Err(error),
                        Err(_) => false,
                    };
                    same_target &= current;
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
                let classified = classify_fill(
                    text,
                    &before.value,
                    &actual,
                    state_changed,
                    allow_extra_line_breaks,
                );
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
                    let strict_now = plan == WritePlan::DirectWrite
                        && scan == ReadbackScan::PrePaste
                        && may_paste_after_strict_scan(
                            classified,
                            &before.value,
                            !state_changed,
                            &readback,
                        );
                    if strict_now
                        && strict_direct_paste_target(
                            self.pid,
                            field.app.0,
                            Some(&now.window),
                            window_frame,
                            &now.node,
                            now.frame,
                            &before.value,
                            text,
                            cancel,
                        )?
                    {
                        record_text_readback("strict", &readback);
                        pilot::replace_paste(self.pid, text, cancel)?;
                        let readback = verify_pasted_text(
                            self.pid,
                            field.app.0,
                            Some(&now.window),
                            window_frame,
                            &now.node,
                            &now.node,
                            now.frame,
                            &before.value,
                            text,
                            cancel,
                        )?;
                        record_owned_readback(self.pid, Some(&now.window), window_frame, &readback);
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
                            record_owned_readback(
                                self.pid,
                                Some(&now.window),
                                window_frame,
                                &readback,
                            );
                            record_text_readback("success", &readback);
                            return cancel.check();
                        }
                        last_readback = Some(readback);
                    }
                    // A setter that returned success with a partial, foreign
                    // or state-changed result is terminal. Never paste a
                    // second copy over an outcome we cannot trust.
                    if classified.category != FillMismatch::Unchanged || !before.value.is_empty() {
                        if let Some(readback) = &last_readback {
                            record_text_readback("final", readback);
                        }
                        return Err(format_fill_error(classified, text));
                    }
                    let strict_readback = plan == WritePlan::DirectWrite
                        && last_readback.as_ref().is_some_and(|readback| {
                            may_paste_after_strict_scan(
                                classified,
                                &before.value,
                                !state_changed,
                                readback,
                            )
                        });
                    if strict_readback
                        && strict_direct_paste_target(
                            self.pid,
                            field.app.0,
                            Some(&now.window),
                            window_frame,
                            &now.node,
                            now.frame,
                            &before.value,
                            text,
                            cancel,
                        )?
                    {
                        if let Some(readback) = &last_readback {
                            record_text_readback("strict", readback);
                        }
                        pilot::replace_paste(self.pid, text, cancel)?;
                        let readback = verify_pasted_text(
                            self.pid,
                            field.app.0,
                            Some(&now.window),
                            window_frame,
                            &now.node,
                            &now.node,
                            now.frame,
                            &before.value,
                            text,
                            cancel,
                        )?;
                        record_owned_readback(self.pid, Some(&now.window), window_frame, &readback);
                        return cancel.check();
                    }
                    if let Some(readback) = &last_readback {
                        record_text_readback("final", readback);
                    }
                    return Err(format_fill_error(classified, text));
                }
                let pause = Duration::from_millis(40)
                    .min(deadline.saturating_duration_since(Instant::now()));
                if !pause.is_zero() {
                    std::thread::sleep(pause);
                }
            }
        })
    }
}

unsafe fn fill_state_changed(
    pid: i32,
    app: Obj,
    window: Option<&Owned>,
    window_frame: NSRect,
    node: &Owned,
    node_frame: NSRect,
    focus: Option<&Owned>,
    cancel: &Cancel,
) -> Result<bool, String> {
    cancel.check()?;
    let front = active();
    let current_window = attr(app, "AXFocusedWindow");
    let current_focus = attr(app, "AXFocusedUIElement");
    Ok((front != pid && front != std::process::id() as i32)
        || window.is_some_and(|window| {
            current_window
                .as_ref()
                .is_none_or(|current| !CFEqual(current.0, window.0))
                || pilot::frame_of(window.0) != Some(window_frame)
        })
        || pilot::frame_of(node.0) != Some(node_frame)
        || !same_element(focus, current_focus.as_ref()))
}

/// Verify the one permitted paste fallback. It never pastes a second time:
/// delayed original-node updates and replaced rich-editor nodes are handled
/// by the same sticky readback schedule used by the direct AX write path.
pub(super) unsafe fn verify_pasted_text(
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
        let state_changed = fill_state_changed(
            pid,
            app,
            window,
            window_frame,
            node,
            node_frame,
            Some(focus),
            cancel,
        )?;
        let actual = string_value(node.0, "AXValue").unwrap_or_default();
        let allow_extra_line_breaks = string(node.0, "AXRole") == "AXTextArea";
        let classified = classify_fill(
            text,
            before,
            &actual,
            state_changed,
            allow_extra_line_breaks,
        );
        if classified.category == FillMismatch::Exact {
            let readback = original_exact_readback(pid, app, window, window_frame, focus, text);
            record_text_readback("success", &readback);
            return Ok(readback);
        }
        let scan =
            schedule.decide_after_paste(classified.category, readback_elapsed_ms(started_at));
        if scan != ReadbackScan::None {
            let readback =
                confirm_written_text(pid, app, window, window_frame, focus, node.0, text, cancel)?;
            schedule.finish_scan(readback_elapsed_ms(started_at));
            if readback.confirmed {
                record_text_readback("success", &readback);
                return Ok(readback);
            }
            last_readback = Some(readback);
        }
        if Instant::now() >= deadline {
            if !schedule.final_scan_done() {
                let readback = confirm_written_text(
                    pid,
                    app,
                    window,
                    window_frame,
                    focus,
                    node.0,
                    text,
                    cancel,
                )?;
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
        let pause =
            Duration::from_millis(40).min(deadline.saturating_duration_since(Instant::now()));
        if !pause.is_zero() {
            std::thread::sleep(pause);
        }
    }
}

/// Re-check every precondition immediately before the one permitted paste
/// fallback after a direct AXValue write to an originally empty field. This
/// path is only for `WritePlan::DirectWrite`; owned-draft replacement and
/// read-only fields use the dedicated strict paste helpers instead.
pub(super) unsafe fn strict_direct_paste_target(
    pid: i32,
    app: Obj,
    window: Option<&Owned>,
    window_frame: NSRect,
    focus: &Owned,
    expected_frame: NSRect,
    before: &str,
    target: &str,
    cancel: &Cancel,
) -> Result<bool, String> {
    cancel.check()?;
    let front = active();
    if front != pid && front != std::process::id() as i32 {
        return Ok(false);
    }
    let current = current_window(app).ok().flatten();
    let window_ok = window.is_some_and(|window| {
        current
            .as_ref()
            .is_some_and(|current| CFEqual(current.0, window.0))
            && pilot::frame_of(window.0) == Some(window_frame)
    });
    if !window_ok {
        return Ok(false);
    }
    let actual = attr(app, "AXFocusedUIElement");
    let Some(node) = actual else {
        return Ok(false);
    };
    if !CFEqual(node.0, focus.0) {
        return Ok(false);
    }
    if pilot::frame_of(node.0) != Some(expected_frame) {
        return Ok(false);
    }
    let role = string(node.0, "AXRole");
    let value = string_value(node.0, "AXValue");
    let direct_write = ax_value_directly_writable(node.0);
    let enabled = boolean(node.0, "AXEnabled");
    let protected = observe::protected(node.0);
    let plan = write_plan_for_owner(
        &role,
        enabled,
        protected,
        direct_write,
        Some(before),
        target,
        false,
    );
    Ok(value.as_deref() == Some(before)
        && plan == WritePlan::DirectWrite
        && strict_direct_paste_preconditions(
            direct_write,
            before,
            target,
            &role,
            enabled,
            protected,
        ))
}

struct PasteCandidate {
    node: Owned,
    frame: NSRect,
    role: String,
    value: String,
    identity: Option<DraftFieldIdentity>,
    direct_write: bool,
    enabled: Option<bool>,
    protected: bool,
}

pub(super) unsafe fn ax_value_directly_writable(node: Obj) -> bool {
    let key = ns("AXValue");
    let mut settable = 0u8;
    AXUIElementIsAttributeSettable(node, Retained::as_ptr(&key) as Obj, &mut settable) == 0
        && settable != 0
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
    if !current
        .as_ref()
        .is_some_and(|current| CFEqual(current.0, window.0))
        || pilot::frame_of(window.0) != Some(window_frame)
    {
        return Err("目标窗口已变化".into());
    }
    let expected_identity = draft_field_identity(
        pid,
        Some(window),
        window_frame,
        expected_node,
        expected_frame,
    );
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
    let unchanged = current
        .as_ref()
        .is_some_and(|current| CFEqual(current.0, window.0))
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
        owned_identity.is_some_and(|owned| identity == owned)
            && ledger_owner(identity, &candidate.value)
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
pub(super) unsafe fn focus_readonly_paste_target(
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
    let identity = draft_field_identity(
        pid,
        Some(window),
        window_frame,
        expected_node,
        expected_frame,
    );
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
    if !current
        .as_ref()
        .is_some_and(|current| CFEqual(current.0, window.0))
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
    let already_focused =
        attr(app, "AXFocusedUIElement").is_some_and(|focus| CFEqual(focus.0, candidate.node.0));
    if !already_focused {
        let key = ns("AXFocused");
        let result = AXUIElementSetAttributeValue(
            candidate.node.0,
            Retained::as_ptr(&key) as Obj,
            kCFBooleanTrue,
        );
        if result != 0 {
            return Err(format!(
                "聚焦只读输入区失败（AX 错误 {result}），未执行粘贴"
            ));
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
        if !current
            .as_ref()
            .is_some_and(|current| CFEqual(current.0, window.0))
            || pilot::frame_of(window.0) != Some(window_frame)
        {
            return Err("聚焦后目标窗口已变化，未执行粘贴".into());
        }
        let focus = attr(app, "AXFocusedUIElement");
        if focus
            .as_ref()
            .is_some_and(|focus| CFEqual(focus.0, candidate.node.0))
        {
            let value = string_value(candidate.node.0, "AXValue").ok_or("无法读取字段")?;
            let current_identity = draft_field_identity(
                pid,
                Some(window),
                window_frame,
                &candidate.node,
                candidate.frame,
            );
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
pub(super) unsafe fn strict_readonly_paste_target(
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
    if !current
        .as_ref()
        .is_some_and(|current| CFEqual(current.0, window.0))
        || pilot::frame_of(window.0) != Some(window_frame)
    {
        return Ok(false);
    }
    let actual_focus = attr(app, "AXFocusedUIElement");
    if !actual_focus
        .as_ref()
        .is_some_and(|focus| CFEqual(focus.0, focused.0))
    {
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

pub(super) fn format_fill_reason(result: FillResult, expected: &str) -> String {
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
            if expected.contains('\r') {
                "，含 CR"
            } else {
                ""
            },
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

pub(super) fn format_fill_error(result: FillResult, expected: &str) -> String {
    format!(
        "未能精确读回预期文字：{}；已停止，请核对字段",
        format_fill_reason(result, expected)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_budget_counts_unique_nodes_and_reuses_limits() {
        let mut budget = ScanBudget::new();
        let initial = budget.remaining_nodes();
        assert_eq!(initial, AX_SCAN_NODE_LIMIT);
        assert!(initial > 1619);
        assert_eq!(
            budget.admit_at(7, Duration::ZERO).unwrap(),
            ScanAdmission::Visit
        );
        assert_eq!(
            budget.admit_at(7, Duration::ZERO).unwrap(),
            ScanAdmission::Duplicate
        );
        assert_eq!(budget.remaining_nodes(), initial - 1);

        budget.limit = 2;
        assert_eq!(
            budget.admit_at(8, Duration::ZERO).unwrap(),
            ScanAdmission::Visit
        );
        assert_eq!(budget.remaining_nodes(), 0);
        // A duplicate seen before the limit is still a duplicate rather than
        // consuming a fresh node from a subsequent root scan.
        assert_eq!(
            budget.admit_at(7, Duration::ZERO).unwrap(),
            ScanAdmission::Duplicate
        );
        assert_eq!(budget.remaining_nodes(), 0);
        let error = budget.admit_at(9, Duration::ZERO).unwrap_err();
        assert!(error.starts_with("[BLOCKED_OBSERVATION_INCOMPLETE]"));
        assert!(error.contains("不表示控件不存在"));
        assert_eq!(budget.nodes, 2);
    }

    #[test]
    fn scan_budget_deadline_is_shared_and_stops_further_nodes() {
        let mut budget = ScanBudget::new();
        assert_eq!(
            budget
                .admit_at(
                    1,
                    AX_SCAN_TIME_LIMIT.saturating_sub(Duration::from_millis(1))
                )
                .unwrap(),
            ScanAdmission::Visit
        );
        let error = budget.admit_at(2, AX_SCAN_TIME_LIMIT).unwrap_err();
        assert!(error.starts_with("[BLOCKED_OBSERVATION_INCOMPLETE]"));
        assert_eq!(budget.nodes, 1);
    }

    #[test]
    fn cumulative_scan_budget_never_turns_incomplete_into_a_miss() {
        let mut budget = ScanBudget::new();
        budget.limit = 2;
        assert_eq!(
            budget.admit_at(1, Duration::ZERO).unwrap(),
            ScanAdmission::Visit
        );
        budget.begin_attempt();
        assert_eq!(
            budget.admit_at(2, Duration::ZERO).unwrap(),
            ScanAdmission::Visit
        );
        budget.begin_attempt();
        let error = budget.admit_at(3, Duration::ZERO).unwrap_err();
        assert!(error.starts_with("[BLOCKED_OBSERVATION_INCOMPLETE]"));
        assert!(error.contains("不得据此进行坐标猜测"));
        assert_eq!(budget.attempts, 2);
        assert_eq!(budget.nodes, 2);
    }

    #[test]
    fn full_window_limit_accepts_real_large_electron_windows() {
        assert!(FULL_WINDOW_SCAN_NODE_LIMIT > 1619);
        assert!(AX_SCAN_NODE_LIMIT >= FULL_WINDOW_SCAN_NODE_LIMIT);
        assert!(OBSERVATION_INCOMPLETE.contains("不表示控件不存在"));
        assert!(OBSERVATION_INCOMPLETE.contains("不得据此进行坐标猜测"));
    }

    #[test]
    fn wait_scan_budget_is_strictly_bounded_below_a_general_lookup() {
        let general = ScanBudget::new();
        let wait = ScanBudget::for_wait();
        assert!(wait.limit < general.limit);
        assert!(wait.limit == WAIT_SCAN_NODE_LIMIT);
        assert!(wait.max_duration < general.max_duration);
        assert!(wait.max_duration == WAIT_SCAN_TIME_LIMIT);
        assert!(WAIT_SCAN_NODE_LIMIT < AX_SCAN_NODE_LIMIT);
        assert!(WAIT_SCAN_TIME_LIMIT < AX_SCAN_TIME_LIMIT);
    }

    #[test]
    fn observation_incomplete_is_only_a_leading_capability_code() {
        assert!(observation_incomplete(OBSERVATION_INCOMPLETE));
        assert!(observation_incomplete(
            "  [BLOCKED_OBSERVATION_INCOMPLETE] 窗口观察未完整稳定"
        ));
        assert!(!observation_incomplete(
            "工具说明包含 [BLOCKED_OBSERVATION_INCOMPLETE] 但不是首行错误"
        ));
        assert!(!observation_incomplete(
            "工具执行失败：[BLOCKED_OBSERVATION_INCOMPLETE] 已包装成普通失败"
        ));
        assert!(!observation_incomplete("[BLOCKED_PERMISSION_AX] 权限不足"));
    }

    #[test]
    fn provisional_wait_errors_only_allow_transient_observation_or_context_changes() {
        for error in [
            "目标窗口发生变化，请重新观察",
            "[BLOCKED_WINDOW_NOT_READY] 观察期间窗口或焦点改变，请重新观察",
            "读取期间窗口已变化，请重新观察",
            OBSERVATION_INCOMPLETE,
            "[BLOCKED_OBSERVATION_INCOMPLETE] 窗口观察未完整稳定",
        ] {
            assert!(provisional_wait_error(error), "{error}");
        }
        for error in [
            "[BLOCKED_PERMISSION_AX] 需要辅助功能权限才能观察窗口",
            "[BLOCKED_PERMISSION_SCREEN] 需要屏幕录制权限",
            "[BLOCKED_APP_NOT_FOUND] 目标应用已退出",
            "[BLOCKED_APP_AMBIGUOUS] 找到多个 Codex 应用",
            "[BLOCKED_SCREEN_LOCKED] 屏幕已锁定",
            "工具执行失败：目标不存在",
            "目标应用已离开前台",
        ] {
            assert!(!provisional_wait_error(error), "{error}");
        }
    }

    #[test]
    fn incomplete_wait_state_is_explicit_and_cleared_with_the_cache() {
        let (tx, _rx) = UiSender::channel();
        let mut ax = Ax::new(42, tx, 1, NSSize::new(1440., 900.));

        ax.wait_incomplete = true;
        ax.clear_wait_cache();
        assert!(!ax.wait_incomplete);

        ax.wait_incomplete = true;
        ax.wait_baseline = None;
        ax.wait_refreshed_at = Some(Instant::now());
        ax.clear_wait_cache();
        assert!(ax.wait_baseline.is_none());
        assert!(ax.wait_refreshed_at.is_none());
        assert!(!ax.wait_rechecked);
        assert!(!ax.wait_incomplete);
    }

    #[test]
    fn scan_budget_resets_seen_per_attempt_but_keeps_cumulative_limits() {
        let mut budget = ScanBudget::new();
        budget.begin_attempt();
        assert_eq!(
            budget.admit_at(7, Duration::ZERO).unwrap(),
            ScanAdmission::Visit
        );
        assert_eq!(budget.nodes, 1);

        // The next lazy-tree attempt must revisit the same AX node; a stale
        // visited set would silently skip the whole tree.
        budget.begin_attempt();
        assert_eq!(
            budget.admit_at(7, Duration::ZERO).unwrap(),
            ScanAdmission::Visit
        );
        assert_eq!(budget.nodes, 2);
        assert_eq!(budget.attempts, 2);

        budget.begin_attempt();
        assert_eq!(
            budget.admit_at(8, Duration::ZERO).unwrap(),
            ScanAdmission::Visit
        );
        assert_eq!(budget.nodes, 3);
        assert!(budget.attempts == 3);
    }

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

    #[test]
    fn fill_classification_is_exact_and_lossless() {
        let result = classify_fill("  alpha\r\nbeta\n", "old", "  alpha\r\nbeta\n", false, true);
        assert_eq!(result.category, FillMismatch::Exact);
        assert_eq!(result.expected_lines, 3);
        assert_eq!(result.actual_lines, 3);

        let trimmed = classify_fill("  alpha\r\nbeta\n", "old", "alpha\r\nbeta", false, true);
        assert_eq!(trimmed.category, FillMismatch::UnknownNonEmpty);
        assert_eq!(trimmed.first_diff, Some(0));
    }

    #[test]
    fn fill_classification_covers_every_failure_shape() {
        let unchanged = classify_fill("new", "old", "old", false, true);
        assert_eq!(unchanged.category, FillMismatch::Unchanged);

        let prefix = classify_fill("完整内容", "", "完整", false, true);
        assert_eq!(prefix.category, FillMismatch::Prefix);

        let foreign = classify_fill("expected", "", "other", false, true);
        assert_eq!(foreign.category, FillMismatch::UnknownNonEmpty);

        let empty = classify_fill("expected", "old", "", false, true);
        assert_eq!(empty.category, FillMismatch::Empty);

        let changed = classify_fill("expected", "", "", true, true);
        assert_eq!(changed.category, FillMismatch::StateChanged);
    }

    #[test]
    fn textarea_allows_only_added_line_breaks_and_preserves_all_content() {
        let expected = "第一段：https://bugstack.cn\n第二段";
        let reflowed = "第一段：\nhttps://bugstack.cn\n第二段";
        let (matched, adjusted) = text_content_match(expected, reflowed, true);
        assert!(matched);
        assert!(adjusted);
        assert_eq!(
            classify_fill(expected, "", reflowed, true, true).category,
            FillMismatch::Exact
        );

        // The exception is target-restricted and one-way.
        assert_eq!(
            classify_fill(expected, "", reflowed, false, false).category,
            FillMismatch::UnknownNonEmpty
        );
        let removed = "第一段：https://bugstack.cn第二段";
        assert_eq!(
            classify_fill(expected, "", removed, false, true).category,
            FillMismatch::UnknownNonEmpty
        );
        let changed = "第一段：\nhttps://bugstack.com\n第二段";
        assert_eq!(
            classify_fill(expected, "", changed, false, true).category,
            FillMismatch::UnknownNonEmpty
        );
        let spaces = "第一段： \nhttps://bugstack.cn\n第二段";
        assert_eq!(
            classify_fill(expected, "", spaces, false, true).category,
            FillMismatch::UnknownNonEmpty
        );
    }

    #[test]
    fn exact_readback_confirms_write_despite_focus_churn() {
        let changed = classify_fill("expected", "old", "expected", true, true);
        assert_eq!(changed.category, FillMismatch::Exact);

        // State churn still makes a non-exact readback indeterminate instead
        // of pretending the write was unchanged, partial, or empty.
        let changed = classify_fill("expected", "old", "old", true, true);
        assert_eq!(changed.category, FillMismatch::StateChanged);
    }

    #[test]
    fn editable_roles_are_separated_from_custom_controls() {
        for role in ["AXTextField", "AXSearchField", "AXTextArea"] {
            assert!(ax_text_role(role), "{role}");
        }
        for role in ["AXGroup", "AXStaticText", "AXButton", ""] {
            assert!(!ax_text_role(role), "{role}");
        }
    }

    #[test]
    fn write_plan_rejects_every_unsafe_field_state() {
        assert_eq!(
            write_plan("AXTextField", None, true, true, Some(""), "新内容"),
            WritePlan::RejectProtected
        );
        assert_eq!(
            write_plan("AXTextField", Some(false), false, true, Some(""), "新内容"),
            WritePlan::RejectDisabled
        );
        assert_eq!(
            write_plan("AXButton", Some(true), false, true, Some(""), "新内容"),
            WritePlan::RejectNonText
        );
        assert_eq!(
            write_plan("AXTextField", Some(true), false, true, None, "新内容"),
            WritePlan::RejectUnknownValue
        );
        assert_eq!(
            write_plan(
                "AXTextField",
                Some(true),
                false,
                true,
                Some("已有草稿"),
                "新内容"
            ),
            WritePlan::RejectExistingDraft
        );
    }

    #[test]
    fn write_plan_accepts_only_verified_noop_or_empty_write_paths() {
        assert_eq!(
            write_plan(
                "AXTextField",
                Some(true),
                false,
                true,
                Some("新内容"),
                "新内容"
            ),
            WritePlan::NoOp
        );
        assert_eq!(
            write_plan("AXTextArea", Some(true), false, true, Some(""), "新内容"),
            WritePlan::DirectWrite
        );
        assert_eq!(
            write_plan("AXTextArea", Some(true), false, false, Some(""), "新内容"),
            WritePlan::ReadonlyPaste
        );
        assert_eq!(
            write_plan(
                "AXTextArea",
                Some(true),
                false,
                false,
                Some("已有草稿"),
                "新内容"
            ),
            WritePlan::RejectExistingDraft
        );
    }

    fn draft_identity(pid: i32, frame: [u64; 4]) -> DraftFieldIdentity {
        DraftFieldIdentity {
            pid,
            window_identity: "window-a".into(),
            field_identity: "field-a".into(),
            frame,
        }
    }

    #[test]
    fn draft_ledger_requires_exact_identity_and_dual_hash_match() {
        let mut ledger = DraftLedger::new();
        let identity = draft_identity(7, [1, 2, 3, 4]);
        let other_identity = draft_identity(7, [1, 2, 3, 5]);
        let original = DraftFingerprint::text("已确认草稿");
        ledger.record(identity.clone(), original);
        assert!(ledger.owner_direct(&identity, original));
        assert!(!ledger.owner_direct(&other_identity, original));
        assert!(!ledger.owner_direct(&identity, DraftFingerprint::text("已确认草稿（变更）")));
        assert_eq!(
            ledger.owner_direct(&identity, original),
            true,
            "matching ownership should be reusable"
        );
    }

    #[test]
    fn draft_ledger_records_only_confirmed_nonempty_actual_readback() {
        let mut ledger = DraftLedger::new();
        let identity = draft_identity(9, [2, 3, 4, 5]);
        let requested = "请求文本";
        let actual = "实际读回文本";
        let mut readback = readback();
        readback.confirmed = false;
        readback.exact_value = Some(actual.into());
        record_readback_for_identity(&mut ledger, Some(identity.clone()), &readback);
        assert!(!ledger.owner_direct(&identity, DraftFingerprint::text(requested)));
        assert!(!ledger.owner_direct(&identity, DraftFingerprint::text(actual)));

        readback.confirmed = true;
        readback.exact_proven = true;
        record_readback_for_identity(&mut ledger, Some(identity.clone()), &readback);
        assert!(ledger.owner_direct(&identity, DraftFingerprint::text(actual)));
        assert!(!ledger.owner_direct(&identity, DraftFingerprint::text(requested)));

        let empty = self::readback();
        let mut empty = empty;
        empty.confirmed = true;
        empty.exact_value = Some(String::new());
        let other = draft_identity(10, [2, 3, 4, 5]);
        record_readback_for_identity(&mut ledger, Some(other.clone()), &empty);
        assert!(!ledger.owner_direct(&other, DraftFingerprint::text("")));
    }

    #[test]
    fn draft_ledger_normalizes_rich_editor_breaks_by_actual_value() {
        let mut ledger = DraftLedger::new();
        let identity = draft_identity(11, [3, 4, 5, 6]);
        let requested = "第一行第二行";
        let actual = "第一行\n第二行";
        assert!(text_content_match(requested, actual, true).0);
        let mut readback = readback();
        readback.confirmed = true;
        readback.exact_proven = true;
        readback.exact_value = Some(actual.into());
        record_readback_for_identity(&mut ledger, Some(identity.clone()), &readback);
        assert!(ledger.owner_direct(&identity, DraftFingerprint::text(actual)));
        assert!(!ledger.owner_direct(&identity, DraftFingerprint::text(requested)));
    }

    #[test]
    fn draft_ledger_evicts_the_oldest_entry_at_capacity() {
        let mut ledger = DraftLedger::new();
        for index in 0..DRAFT_LEDGER_CAPACITY {
            let identity = draft_identity(20 + index as i32, [index as u64 + 1, 0, 0, 0]);
            ledger.record(identity, DraftFingerprint::text(&format!("draft-{index}")));
        }
        assert_eq!(ledger.entries.len(), DRAFT_LEDGER_CAPACITY);
        let newest = draft_identity(20 + DRAFT_LEDGER_CAPACITY as i32, [999, 0, 0, 0]);
        ledger.record(newest.clone(), DraftFingerprint::text("newest"));
        assert_eq!(ledger.entries.len(), DRAFT_LEDGER_CAPACITY);
        let oldest = draft_identity(20, [1, 0, 0, 0]);
        assert!(!ledger.owner_direct(&oldest, DraftFingerprint::text("draft-0")));
        assert!(ledger.owner_direct(&newest, DraftFingerprint::text("newest")));
    }

    #[test]
    fn write_plan_for_owner_distinguishes_owned_replacement_routes() {
        assert_eq!(
            write_plan_for_owner(
                "AXTextArea",
                Some(true),
                false,
                true,
                Some("旧草稿"),
                "新草稿",
                true
            ),
            WritePlan::ReplaceOwnedDirect
        );
        assert_eq!(
            write_plan_for_owner(
                "AXTextArea",
                Some(true),
                false,
                false,
                Some("旧草稿"),
                "新草稿",
                true
            ),
            WritePlan::ReplaceOwnedPaste
        );
        assert_eq!(
            write_plan_for_owner(
                "AXTextArea",
                Some(true),
                false,
                true,
                Some("旧草稿"),
                "新草稿",
                false
            ),
            WritePlan::RejectExistingDraft
        );
        assert_eq!(
            write_plan_for_owner(
                "AXTextArea",
                Some(true),
                false,
                true,
                Some(""),
                "新草稿",
                true
            ),
            WritePlan::DirectWrite
        );
        assert_eq!(
            write_plan_for_owner("AXTextArea", Some(true), false, true, None, "新草稿", true),
            WritePlan::RejectUnknownValue
        );
    }

    #[test]
    fn readonly_paste_preconditions_allow_empty_or_owned_only() {
        let identity = draft_identity(30, [1, 2, 3, 4]);
        assert!(readonly_paste_preconditions(
            false,
            "",
            "新内容",
            "AXTextArea",
            Some(true),
            false,
            Some(&identity),
            None,
            false
        ));
        assert!(readonly_paste_preconditions(
            false,
            "旧草稿",
            "新内容",
            "AXTextArea",
            Some(true),
            false,
            Some(&identity),
            Some(&identity),
            true
        ));
        assert!(!readonly_paste_preconditions(
            false,
            "旧草稿",
            "新内容",
            "AXTextArea",
            Some(true),
            false,
            Some(&identity),
            None,
            false
        ));
        assert!(!readonly_paste_preconditions(
            false,
            "旧草稿",
            "新内容",
            "AXTextArea",
            Some(true),
            false,
            Some(&identity),
            Some(&identity),
            false
        ));
        assert!(
            readonly_paste_preconditions(
                false,
                "新内容",
                "新内容",
                "AXTextArea",
                Some(true),
                false,
                Some(&identity),
                None,
                false
            ) == false
        );
        assert!(!readonly_paste_preconditions(
            true,
            "",
            "新内容",
            "AXTextArea",
            Some(true),
            false,
            None,
            None,
            false
        ));
    }

    #[test]
    fn readback_metrics_never_include_field_contents_or_refs() {
        let mut evidence = readback();
        evidence.confirmed = true;
        evidence.exact_value = Some("敏感草稿正文".into());
        let metrics = readback_metrics(&evidence);
        let serialized = metrics.to_string();
        assert!(!serialized.contains("敏感草稿正文"));
        assert!(!serialized.contains("exact_value"));
        assert!(!serialized.contains("exact_node"));
        assert!(!serialized.contains("exact_frame"));
    }

    fn readback() -> TextReadback {
        TextReadback {
            original_state: OriginalTextState::Empty,
            focus_present: true,
            focus_role: "AXTextArea".into(),
            focus_protected: false,
            focus_value_exact: false,
            app_foreground: true,
            window_unchanged: true,
            scan_attempted: true,
            scan_complete: true,
            scan_truncated: false,
            protected_seen: false,
            nodes: 1072,
            exact_matches: 0,
            newline_adjusted: false,
            confirmed: false,
            exact_value: None,
            exact_node: None,
            exact_frame: None,
            exact_proven: false,
        }
    }

    #[test]
    fn empty_field_requests_one_strict_pre_paste_scan_then_becomes_sticky() {
        let mut schedule = ReadbackSchedule::default();
        assert_eq!(
            schedule.decide(FillMismatch::Unchanged, true, 699),
            ReadbackScan::None
        );
        assert_eq!(
            schedule.decide(FillMismatch::Unchanged, true, 700),
            ReadbackScan::PrePaste
        );
        schedule.finish_scan(700);

        assert_eq!(
            schedule.decide(FillMismatch::Unchanged, true, 701),
            ReadbackScan::None
        );
        assert_eq!(
            schedule.decide(FillMismatch::Unchanged, true, 880),
            ReadbackScan::Periodic,
            "an unchanged original node after PrePaste must stay sticky"
        );
        schedule.finish_scan(880);
        for elapsed in (881..READBACK_DEADLINE_MS).step_by(40) {
            let decision = schedule.decide(FillMismatch::Unchanged, true, elapsed);
            assert_ne!(
                decision,
                ReadbackScan::PrePaste,
                "PrePaste must be requested only once"
            );
        }
    }

    #[test]
    fn observed_change_stays_sticky_when_original_node_is_unchanged_again() {
        let mut schedule = ReadbackSchedule::default();
        assert_eq!(
            schedule.decide(FillMismatch::StateChanged, false, 100),
            ReadbackScan::Periodic
        );
        schedule.finish_scan(100);
        assert_eq!(
            schedule.decide(FillMismatch::Unchanged, false, 280),
            ReadbackScan::Periodic
        );
    }

    #[test]
    fn late_replacement_after_state_change_can_confirm_an_exact_value() {
        let mut schedule = ReadbackSchedule::default();
        assert_eq!(
            schedule.decide(FillMismatch::StateChanged, false, 100),
            ReadbackScan::Periodic
        );
        schedule.finish_scan(100);
        assert_eq!(
            schedule.decide(FillMismatch::Unchanged, false, 280),
            ReadbackScan::Periodic
        );

        let late = scan(
            true,
            true,
            true,
            false,
            vec![node("AXTextArea", true, true, true, Some("完整资料"))],
        );
        assert!(window_text_confirms("完整资料", &late));
    }

    #[test]
    fn readback_deadline_requests_one_final_scan() {
        let mut schedule = ReadbackSchedule::default();
        assert_eq!(
            schedule.decide(FillMismatch::Unchanged, true, READBACK_DEADLINE_MS),
            ReadbackScan::Final
        );
        assert!(schedule.final_scan_done());
        schedule.finish_scan(READBACK_DEADLINE_MS);
        assert_eq!(
            schedule.decide(FillMismatch::Unchanged, true, READBACK_DEADLINE_MS + 1),
            ReadbackScan::None
        );
    }

    #[test]
    fn paste_verification_never_requests_pre_paste() {
        let mut schedule = ReadbackSchedule::default();
        assert_eq!(
            schedule.decide_after_paste(FillMismatch::Unchanged, 700),
            ReadbackScan::Periodic
        );
        schedule.finish_scan(700);
        assert_eq!(
            schedule.decide_after_paste(FillMismatch::Unchanged, 880),
            ReadbackScan::Periodic
        );
    }

    #[test]
    fn paste_fallback_requires_every_strict_precondition() {
        let unchanged = classify_fill("new", "", "", false, true);
        let valid = readback();
        assert!(may_paste_after_strict_scan(unchanged, "", true, &valid));

        let nonempty = classify_fill("new", "old", "old", false, true);
        assert!(!may_paste_after_strict_scan(nonempty, "old", true, &valid));
        let changed = classify_fill("new", "", "", true, true);
        assert!(!may_paste_after_strict_scan(changed, "", true, &valid));
        let partial = classify_fill("new", "", "n", false, true);
        assert!(!may_paste_after_strict_scan(partial, "", true, &valid));
        assert!(!may_paste_after_strict_scan(unchanged, "", false, &valid));

        let mut wrong = readback();
        wrong.focus_present = false;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.focus_role = "AXButton".into();
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.focus_protected = true;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.focus_value_exact = true;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.app_foreground = false;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.window_unchanged = false;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.scan_attempted = false;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.scan_complete = false;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.scan_truncated = true;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.protected_seen = true;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.exact_matches = 1;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.exact_matches = 2;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.confirmed = true;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
        let mut wrong = readback();
        wrong.original_state = OriginalTextState::Other;
        assert!(!may_paste_after_strict_scan(unchanged, "", true, &wrong));
    }

    fn scan(
        app_foreground: bool,
        window_unchanged: bool,
        complete: bool,
        protected_seen: bool,
        candidates: Vec<ScannedTextNode>,
    ) -> WindowTextScan {
        WindowTextScan {
            app_foreground,
            window_unchanged,
            complete,
            protected_seen,
            nodes: 1072,
            candidates,
        }
    }

    fn node(
        role: &str,
        _editable: bool,
        enabled: bool,
        available: bool,
        value: Option<&str>,
    ) -> ScannedTextNode {
        ScannedTextNode {
            node: None,
            frame: None,
            role: role.into(),
            protected: false,
            enabled,
            available,
            value: value.map(str::to_owned),
            #[cfg(test)]
            test_node: None,
        }
    }

    #[test]
    fn window_scan_requires_one_exact_unprotected_text_value() {
        let valid = scan(
            true,
            true,
            true,
            false,
            vec![node("AXTextArea", true, true, true, Some("完整资料"))],
        );
        assert!(window_text_confirms("完整资料", &valid));

        let duplicate = scan(
            true,
            true,
            true,
            false,
            vec![
                node("AXTextArea", true, true, true, Some("完整资料")),
                node("AXTextField", true, true, true, Some("完整资料")),
            ],
        );
        assert!(!window_text_confirms("完整资料", &duplicate));

        for value in [
            None,
            Some(""),
            Some("完整"),
            Some("完整资料（部分）"),
            Some("不同内容"),
        ] {
            let partial = scan(
                true,
                true,
                true,
                false,
                vec![node("AXTextArea", true, true, true, value)],
            );
            assert!(!window_text_confirms("完整资料", &partial), "{value:?}");
        }

        let wrong_role = scan(
            true,
            true,
            true,
            false,
            vec![node("AXStaticText", true, true, true, Some("完整资料"))],
        );
        assert!(!window_text_confirms("完整资料", &wrong_role));

        let read_only_text_area = scan(
            true,
            true,
            true,
            false,
            vec![node("AXTextArea", false, true, true, Some("完整资料"))],
        );
        assert!(window_text_confirms("完整资料", &read_only_text_area));

        let disabled = scan(
            true,
            true,
            true,
            false,
            vec![node("AXTextArea", true, false, true, Some("完整资料"))],
        );
        assert!(!window_text_confirms("完整资料", &disabled));

        let unavailable = scan(
            true,
            true,
            true,
            false,
            vec![node("AXTextArea", true, true, false, Some("完整资料"))],
        );
        assert!(!window_text_confirms("完整资料", &unavailable));

        let mut protected = node("AXTextArea", true, true, true, Some("完整资料"));
        protected.protected = true;
        let protected_candidate = scan(true, true, true, false, vec![protected]);
        assert!(!window_text_confirms("完整资料", &protected_candidate));

        let reflowed = "完整\n资料";
        let textarea = scan(
            true,
            true,
            true,
            false,
            vec![node("AXTextArea", true, true, true, Some(reflowed))],
        );
        assert!(window_text_confirms("完整资料", &textarea));
        let single_line = scan(
            true,
            true,
            true,
            false,
            vec![node("AXTextField", true, true, true, Some(reflowed))],
        );
        assert!(!window_text_confirms("完整资料", &single_line));
    }

    #[test]
    fn window_scan_rejects_truncation_protection_and_context_changes() {
        let exact = || vec![node("AXTextArea", true, true, true, Some("完整资料"))];
        assert!(!window_text_confirms(
            "完整资料",
            &scan(true, true, false, false, exact())
        ));
        assert!(!window_text_confirms(
            "完整资料",
            &scan(true, true, true, true, exact())
        ));
        assert!(!window_text_confirms(
            "完整资料",
            &scan(false, true, true, false, exact())
        ));
        assert!(!window_text_confirms(
            "完整资料",
            &scan(true, false, true, false, exact())
        ));
    }

    fn provenance_node(value: Option<&str>, frame: NSRect, test_node: u64) -> ScannedTextNode {
        let mut candidate = node("AXTextArea", true, true, true, value);
        candidate.frame = Some(frame);
        candidate.test_node = Some(test_node);
        candidate
    }

    fn target_provenance<'a>(
        original: NodeToken<'a>,
        original_frame: NSRect,
        focus: NodeToken<'a>,
        current_focus: Option<NodeToken<'a>>,
    ) -> WindowMatchProvenance<'a> {
        WindowMatchProvenance {
            original: Some(original),
            original_frame: Some(original_frame),
            original_role: "AXTextArea",
            target_focus: Some(focus),
            current_focus,
        }
    }

    #[test]
    fn exact_readback_requires_proven_target_not_a_same_value_field() {
        let target_frame = NSRect::new(NSPoint::new(10., 20.), NSSize::new(120., 30.));
        let other_frame = NSRect::new(NSPoint::new(300., 20.), NSSize::new(120., 30.));
        let original = NodeToken::Test(1);
        let focus = NodeToken::Test(2);

        // The original field still exists without the value. A same-value
        // field elsewhere in the completed window must not confirm the write.
        let unchanged_with_other = scan(
            true,
            true,
            true,
            false,
            vec![
                provenance_node(Some(""), target_frame, 1),
                provenance_node(Some("完整资料"), other_frame, 3),
            ],
        );
        let mismatch = window_content_matches(
            "完整资料",
            &unchanged_with_other,
            target_provenance(original, target_frame, focus, Some(focus)),
        );
        assert_eq!(mismatch.matches, 1);
        assert!(!mismatch.target_confirmed);
        assert!(mismatch.node.is_none());

        // A rich editor may replace the AX node at the original geometry.
        // That replacement is provenance and confirms the exact value.
        let replaced = scan(
            true,
            true,
            true,
            false,
            vec![provenance_node(Some("完整资料"), target_frame, 4)],
        );
        let confirmed = window_content_matches(
            "完整资料",
            &replaced,
            target_provenance(original, target_frame, focus, Some(focus)),
        );
        assert_eq!(confirmed.matches, 1);
        assert!(confirmed.target_confirmed);
        assert_eq!(confirmed.frame, Some(target_frame));

        // Once the original node is gone, a matching replacement at another
        // geometry is still an unrelated field and cannot spoof success.
        let different_frame = scan(
            true,
            true,
            true,
            false,
            vec![provenance_node(Some("完整资料"), other_frame, 5)],
        );
        let unrelated = window_content_matches(
            "完整资料",
            &different_frame,
            target_provenance(original, target_frame, focus, Some(focus)),
        );
        assert_eq!(unrelated.matches, 1);
        assert!(!unrelated.target_confirmed);
        assert!(unrelated.node.is_none());
    }

    #[test]
    fn draft_ledger_rejects_confirmed_readback_without_exact_provenance() {
        let mut ledger = DraftLedger::new();
        let identity = draft_identity(12, [4, 5, 6, 7]);
        let actual = "实际读回文本";
        let mut readback = readback();
        readback.confirmed = true;
        readback.exact_value = Some(actual.into());
        readback.exact_proven = false;
        record_readback_for_identity(&mut ledger, Some(identity.clone()), &readback);
        assert!(!ledger.owner_direct(&identity, DraftFingerprint::text(actual)));
    }
}
