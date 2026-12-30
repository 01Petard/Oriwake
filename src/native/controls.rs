// [INPUT]: AX原生接口和任务目标。
// [OUTPUT]: 维护Ax、控件引用及扫描预算。
// [POS]: 为 workflow 和 pilot 提供辅助功能接口。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Only the worker owns AX references. No Cocoa objects cross the channel.
use super::*;
pub(super) mod clipboard;
pub(super) mod focus;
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
use crate::desktop::scene::{self, Region};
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
    fn CGPreflightPostEventAccess() -> bool;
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
    if AXUIElementCopyAttributeValue(o, Retained::as_ptr(&ns(k)) as Obj, &mut v) == 0 && !v.is_null() {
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
    after: Option<video::FrameMark>,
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
        self.seen.entry(key).or_default().push(Owned(CFRetain(node)));
        self.nodes += 1;
        Ok(ScanAdmission::Visit)
    }

    #[cfg(test)]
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
    error
        .lines()
        .next()
        .is_some_and(|line| line.trim_start().starts_with("[BLOCKED_OBSERVATION_INCOMPLETE]"))
}

fn provisional_wait_error(error: &str) -> bool {
    if observation_incomplete(error) {
        // ui_wait polls until its own deadline. Keep an incomplete scan
        // provisional so task::observe can report the explicit blocked
        // boundary instead of pretending a sparse tree proves absence.
        return true;
    }
    error.lines().next().is_some_and(|line| {
        line.contains("目标窗口发生变化") || line.contains("观察期间窗口或焦点改变") || line.contains("窗口已变化")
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
            && self.evidence.iter().zip(&other.evidence).all(|(a, b)| a.same_as(b))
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
            && previous.as_ref().is_some_and(|prior| unsafe { prior.same_as(&scan) })
        {
            return Ok(scan);
        }
        previous = Some(scan);
        if started.elapsed() >= FULL_WINDOW_RETRY_BUDGET {
            return Err(OBSERVATION_INCOMPLETE.into());
        }
        let pause = FULL_WINDOW_POLL_INTERVAL.min(FULL_WINDOW_RETRY_BUDGET.saturating_sub(started.elapsed()));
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
    if !current.as_ref().is_some_and(|current| CFEqual(current.0, window.0))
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
        if nodes >= FULL_WINDOW_SCAN_NODE_LIMIT || started.elapsed() >= FULL_WINDOW_SCAN_TIME_LIMIT {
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
            value = Some(string_value(node.0, "AXValue").ok_or("无法读取文本字段的完整值，无法确认唯一编辑区")?);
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
                let identity = frame
                    .and_then(|node_frame| draft_field_identity(pid, Some(window), window_frame, &node, node_frame));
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
    if !current.as_ref().is_some_and(|current| CFEqual(current.0, window.0))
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

mod readback;
pub(in crate::native) use readback::*;
mod write_policy;
pub(in crate::native) use write_policy::*;
mod desktop_actions;
mod fill;
mod lookup;
mod paste;
pub(in crate::native) use paste::*;
#[cfg(test)]
mod tests;

mod access;
pub(in crate::native) use access::*;
