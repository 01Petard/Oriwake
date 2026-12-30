// [INPUT]: 窗口树和控件指纹。
// [OUTPUT]: 生成有界观察并判断稳定性。
// [POS]: 向工具桥提供窗口观察和正文读取。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// AX objects stay on this task's worker. The planner gets bounded control
// metadata, never editable values, static document text or native handles.
use super::*;
use serde_json::json;
use std::collections::VecDeque;

const VIEW_SCAN_NODE_LIMIT: usize = 2600;
const VIEW_SCAN_TIME_LIMIT: Duration = Duration::from_millis(850);
const VIEW_CONTROL_DISPLAY_LIMIT: usize = 160;
const VIEW_STABILITY_BUDGET: Duration = Duration::from_millis(2200);
const VIEW_POLL_INTERVAL: Duration = Duration::from_millis(100);
const VIEW_WINDOW_RETRY_BUDGET: Duration = Duration::from_millis(1800);
// Chromium/Electron builds its accessibility tree lazily. A large tree made
// only of empty AXGroup containers is not evidence that the AX bridge has
// produced actionable semantics. Require at least one visible, unprotected
// semantic node (a real control, text, image, heading, etc.) instead.
const FNV_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

pub(in crate::native) struct View {
    pid: i32,
    window: Owned,
    focus: Option<Owned>,
    selection: Option<[isize; 2]>,
    pub(in crate::native) summary: String,
    pub(in crate::native) nodes: usize,
    pub(in crate::native) controls_count: usize,
    pub(in crate::native) semantic_count: usize,
    pub(in crate::native) partial: bool,
    pub(in crate::native) stable: bool,
    pub(in crate::native) ready: bool,
    // True when the scan barely visited anything — the lazy-AX signature of
    // a Chromium/Electron app that has not built its accessibility tree yet.
    pub(in crate::native) sparse: bool,
    // Only a complete, settled, non-sparse observation receives a formal
    // snapshot. The snapshot binds the global session/task/intent/revision
    // identity, so a stale coordinate cannot be reused by another task.
    snapshot: Option<crate::desktop::coordinator::ObservationSnapshot>,
    sampled_at: Instant,
    frame_mark: Option<super::video::FrameMark>,
    // Structural digest over the complete traversal (including controls and
    // tree nodes beyond the response display cap). It never includes editable
    // values, document text, protected contents, or AX handles.
    fingerprint: u64,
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
    fn clone_for_settle(&self) -> View {
        View {
            pid: self.pid,
            window: Owned(unsafe { CFRetain(self.window.0) }),
            focus: self.focus.as_ref().map(|f| Owned(unsafe { CFRetain(f.0) })),
            selection: self.selection,
            summary: self.summary.clone(),
            nodes: self.nodes,
            controls_count: self.controls_count,
            semantic_count: self.semantic_count,
            partial: self.partial,
            stable: self.stable,
            ready: self.ready,
            sparse: self.sparse,
            snapshot: None,
            sampled_at: self.sampled_at,
            frame_mark: self.frame_mark,
            fingerprint: self.fingerprint,
        }
    }
    pub(in crate::native) fn clone_for_retry(&self) -> View {
        let mut cloned = self.clone_for_settle();
        // Unlike the transient comparison copy used while settling, a retry
        // baseline must retain its action-ready snapshot identity. Otherwise
        // `structure_matches` rejects every retained baseline and `ui_wait`
        // either loops to its deadline or hands out coordinates unchecked.
        cloned.snapshot = self.snapshot;
        cloned
    }
    fn is_stable_match(&self, other: &View) -> bool {
        view_identity_matches(
            self.pid,
            self.nodes,
            self.controls_count,
            self.semantic_count,
            self.partial,
            self.sparse,
            &self.summary,
            self.selection,
            self.fingerprint,
            other.pid,
            other.nodes,
            other.controls_count,
            other.semantic_count,
            other.partial,
            other.sparse,
            &other.summary,
            other.selection,
            other.fingerprint,
        ) && unsafe {
            CFEqual(self.window.0, other.window.0) && same_element(self.focus.as_ref(), other.focus.as_ref())
        }
    }
    fn mark_settled(&mut self, cancel: &Cancel) -> Result<(), String> {
        self.stable = !self.partial && !self.sparse;
        self.ready = self.stable;
        if self.stable {
            let snapshot = crate::desktop::coordinator::ObservationSnapshot::new(
                cancel.session_id(),
                cancel.task_id(),
                cancel.intent_id(),
                cancel.revision(),
            );
            cancel.record_snapshot(snapshot)?;
            self.snapshot = Some(snapshot);
            self.frame_mark = Some(super::video::current_frame());
        } else {
            self.snapshot = None;
            self.frame_mark = None;
        }
        if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&self.summary) {
            value["稳定"] = json!(self.stable);
            value["可决策"] = json!(self.ready);
            value["观察标识"] = json!(self.snapshot.map_or(0, |snapshot| snapshot.id.get()));
            self.summary = value.to_string();
        }
        Ok(())
    }
    pub(in crate::native) fn snapshot(&self) -> Option<crate::desktop::coordinator::ObservationSnapshot> {
        self.snapshot
    }
    pub(in crate::native) fn sampled_at(&self) -> Instant {
        self.sampled_at
    }
    pub(in crate::native) fn frame_sequence(&self) -> Option<u64> {
        self.frame_mark
            .filter(|mark| super::video::capture_is_current(mark.capture))
            .map(|mark| mark.sequence)
    }
    pub(in crate::native) fn fingerprint(&self) -> u64 {
        self.fingerprint
    }
    pub(in crate::native) fn is_action_ready(&self) -> bool {
        self.stable
            && self.ready
            && !self.partial
            && !self.sparse
            && self.snapshot.is_some_and(|snapshot| snapshot.is_valid())
    }
    // Semantic-relocation guard comparisons between the observation a plan was
    // made on and a fresh rescan. Window identity must hold for every action;
    // focus identity only matters for actions that target the focused element.
    pub(in crate::native) fn same_window_as(&self, other: &View) -> bool {
        unsafe { CFEqual(self.window.0, other.window.0) }
    }
    pub(in crate::native) fn same_focus_as(&self, other: &View) -> bool {
        unsafe { same_element(self.focus.as_ref(), other.focus.as_ref()) }
    }
    pub(in crate::native) fn window_matches(&self, window: &Owned) -> bool {
        unsafe { CFEqual(self.window.0, window.0) }
    }
    pub(in crate::native) fn still_current(&self, pid: i32, keyboard: bool, cancel: &Cancel) -> Result<bool, String> {
        cancel.check()?;
        if let Some(snapshot) = self.snapshot
            && !cancel.snapshot_is_current(snapshot)?
        {
            return Ok(false);
        }
        if self.pid != pid {
            return Ok(false);
        }
        objc2::rc::autoreleasepool(|_| unsafe {
            let (app, window) = pilot::target(pid)?;
            Ok(CFEqual(self.window.0, window.0)
                && (!keyboard || same_element(self.focus.as_ref(), attr(app.0, "AXFocusedUIElement").as_ref())))
        })
    }
    // One bounded recheck of the real structure plus window/focus identity.
    // Summary comparisons are intentionally insufficient: the displayed
    // controls are capped at 160 while the fingerprint covers the full tree.
    pub(in crate::native) fn still_matches(&self, pid: i32, keyboard: bool, cancel: &Cancel) -> Result<bool, String> {
        self.structure_matches(pid, self.fingerprint, keyboard, cancel)
    }
    // Verify that the complete current AX structure is identical to a
    // previously settled observation. This rejects stale coordinates even
    // when the window frame, screenshot and visible control prefix look the
    // same.
    pub(in crate::native) fn structure_matches(
        &self,
        pid: i32,
        expected_fingerprint: u64,
        keyboard: bool,
        cancel: &Cancel,
    ) -> Result<bool, String> {
        if !self.is_action_ready() || self.pid != pid {
            return Ok(false);
        }
        if !self.still_current(pid, keyboard, cancel)? {
            return Ok(false);
        }
        let current = objc2::rc::autoreleasepool(|_| unsafe { scan(pid, cancel) })?;
        Ok(!current.partial
            && !current.sparse
            && current.fingerprint == expected_fingerprint
            && current.fingerprint == self.fingerprint
            && current.nodes == self.nodes
            && current.controls_count == self.controls_count
            && current.semantic_count == self.semantic_count
            && unsafe {
                CFEqual(self.window.0, current.window.0) && same_element(self.focus.as_ref(), current.focus.as_ref())
            })
    }
}

#[allow(clippy::too_many_arguments)]
fn view_identity_matches(
    pid: i32,
    nodes: usize,
    controls_count: usize,
    semantic_count: usize,
    partial: bool,
    sparse: bool,
    summary: &str,
    selection: Option<[isize; 2]>,
    fingerprint: u64,
    other_pid: i32,
    other_nodes: usize,
    other_controls_count: usize,
    other_semantic_count: usize,
    other_partial: bool,
    other_sparse: bool,
    other_summary: &str,
    other_selection: Option<[isize; 2]>,
    other_fingerprint: u64,
) -> bool {
    pid == other_pid
        && nodes == other_nodes
        && controls_count == other_controls_count
        && semantic_count == other_semantic_count
        && partial == other_partial
        && sparse == other_sparse
        && summary == other_summary
        && selection == other_selection
        && fingerprint == other_fingerprint
}

// A target PID alone does not prove the app is still running or that this
// process is allowed to inspect it. Keep these failures distinguishable so the
// harness can stop retrying an impossible capability instead of spending the
// whole step budget on equivalent observations.
unsafe fn ensure_running(pid: i32) -> Result<(), String> {
    if pid <= 0 || pid == std::process::id() as i32 {
        return Err("[BLOCKED_WINDOW_NOT_READY] 当前没有可操作的目标应用".into());
    }
    let process: Obj = msg_send![
        class!(NSRunningApplication),
        runningApplicationWithProcessIdentifier: pid
    ];
    if process.is_null() {
        return Err("[BLOCKED_APP_NOT_FOUND] 目标应用已退出".into());
    }
    let terminated: Bool = msg_send![process, isTerminated];
    if terminated.as_bool() {
        return Err("[BLOCKED_APP_NOT_FOUND] 目标应用已退出".into());
    }
    Ok(())
}

fn retryable_view_error(error: &str) -> bool {
    error.starts_with("[BLOCKED_WINDOW_NOT_READY]")
}

fn unavailable_ax_windows_message(visible_window: bool, switching: bool) -> String {
    if visible_window {
        if switching {
            "[BLOCKED_WINDOW_NOT_READY] 系统已核实目标应用存在可见窗口，但辅助功能窗口列表暂时不可用，请稍后重试切换窗口，不要重复打开应用".into()
        } else {
            "系统已核实目标应用存在可见窗口，但辅助功能窗口列表暂时不可用；不要重复打开应用，稍后重试 list_windows 或直接观察当前窗口".into()
        }
    } else if switching {
        "[BLOCKED_WINDOW_NOT_READY] 应用没有可访问的窗口列表".into()
    } else {
        "[BLOCKED_WINDOW_NOT_READY] 应用没有可访问的窗口列表".into()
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
        "AXComboBox" => "组合框",
        "AXTextArea" => "编辑区",
        "AXMenuItem" => "菜单项",
        _ => return None,
    })
}

fn known_control_role(role: &str) -> bool {
    role_name(role).is_some() || matches!(role, "AXStaticText" | "AXImage" | "AXComboBox" | "AXMenuButton")
}

fn semantic_role(role: &str) -> bool {
    known_control_role(role) || role == "AXHeading"
}

fn structure_trusted(semantic_count: usize) -> bool {
    semantic_count > 0
}

struct StructureHasher(u64);

impl StructureHasher {
    fn new() -> Self {
        Self(FNV_OFFSET_BASIS)
    }
    fn bytes(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(FNV_PRIME);
        }
        self.0 ^= 0xff;
        self.0 = self.0.wrapping_mul(FNV_PRIME);
    }
    fn tag(&mut self, value: &str) {
        self.bytes(value.as_bytes());
    }
    fn flag(&mut self, name: &str, value: Option<bool>) {
        self.tag(name);
        self.bytes(&[match value {
            Some(true) => 1,
            Some(false) => 2,
            None => 0,
        }]);
    }
    fn number(&mut self, name: &str, value: isize) {
        self.tag(name);
        self.bytes(&(value as i64).to_le_bytes());
    }
    fn f64(&mut self, name: &str, value: f64) {
        self.tag(name);
        self.bytes(&value.to_bits().to_le_bytes());
    }
    fn rect(&mut self, name: &str, value: Option<NSRect>) {
        self.tag(name);
        match value {
            Some(frame) => {
                self.bytes(&[1]);
                // Quantize to whole points: sub-point frame jitter from
                // animations or fractional layouts must not invalidate an
                // otherwise identical tree. Real layout shifts (>= 1pt) and
                // appear/disappear changes still change the fingerprint.
                self.f64("x", frame.origin.x.round());
                self.f64("y", frame.origin.y.round());
                self.f64("w", frame.size.width.round());
                self.f64("h", frame.size.height.round());
            }
            None => self.bytes(&[0]),
        }
    }
}

fn hash_view_root(hasher: &mut StructureHasher, pid: i32, window: Option<NSRect>, modal: bool) {
    hasher.number("pid", pid as isize);
    hasher.rect("window", window);
    hasher.flag("modal", Some(modal));
}

#[allow(clippy::too_many_arguments)]
fn hash_tree_node(
    hasher: &mut StructureHasher,
    role: &str,
    frame: Option<NSRect>,
    enabled: Option<bool>,
    node_protected: bool,
    hidden: bool,
    invisible: bool,
    child_count: usize,
) {
    hasher.tag("node");
    hasher.tag(role);
    hasher.rect("frame", frame);
    hasher.flag("enabled", enabled);
    hasher.flag("protected", Some(node_protected));
    hasher.flag("hidden", Some(hidden));
    hasher.flag("visible", Some(invisible));
    hasher.number("children", child_count as isize);
}

fn hash_control(hasher: &mut StructureHasher, kind: &str, label: Option<&str>, focused: bool, checked: Option<bool>) {
    hasher.tag("control");
    hasher.tag(kind);
    hasher.tag(label.map(str::trim).unwrap_or(""));
    hasher.flag("focused", Some(focused));
    if kind == "复选" {
        hasher.flag("checked", checked);
    }
}

fn hash_view_tail(
    hasher: &mut StructureHasher,
    nodes: usize,
    controls_count: usize,
    semantic_count: usize,
    partial: bool,
    focus_present: bool,
    focus_role: Option<&str>,
) {
    hasher.number("nodes", nodes as isize);
    hasher.number("controls", controls_count as isize);
    hasher.number("semantic", semantic_count as isize);
    hasher.flag("partial", Some(partial));
    hasher.flag("focus", Some(focus_present));
    hasher.tag("focus-role");
    hasher.tag(focus_role.unwrap_or(""));
    // The selected text range is intentionally excluded. A blinking caret or
    // IME movement inside the very field an action targets would otherwise
    // invalidate the whole tree between planning and execution. Selection is
    // still compared explicitly by the settle loop (`view_identity_matches`)
    // and by `after()` change detection, so nothing loses its change signal.
}

#[cfg(test)]
mod fingerprint_tolerance_tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Option<NSRect> {
        Some(NSRect {
            origin: NSPoint { x, y },
            size: NSSize { width: w, height: h },
        })
    }

    fn hashed_rect(frame: Option<NSRect>) -> u64 {
        let mut hasher = StructureHasher::new();
        hasher.rect("frame", frame);
        hasher.0
    }

    #[test]
    fn sub_point_frame_jitter_does_not_change_the_fingerprint() {
        let base = hashed_rect(rect(10.0, 20.0, 300.0, 44.0));
        assert_eq!(hashed_rect(rect(10.4, 20.0, 300.0, 44.0)), base);
        assert_eq!(hashed_rect(rect(10.0, 19.6, 300.0, 44.0)), base);
        assert_eq!(hashed_rect(rect(10.0, 20.0, 300.49, 44.0)), base);
        // A real layout shift (>= half a point past the rounding boundary)
        // must still change the fingerprint.
        assert_ne!(hashed_rect(rect(11.0, 20.0, 300.0, 44.0)), base);
        assert_ne!(hashed_rect(rect(10.0, 20.0, 301.0, 44.0)), base);
    }

    #[test]
    fn absent_and_present_frames_stay_distinguishable() {
        assert_ne!(hashed_rect(None), hashed_rect(rect(0.0, 0.0, 0.0, 0.0)));
    }
}

pub(super) unsafe fn protected(node: Obj) -> bool {
    string(node, "AXSubrole") == "AXSecureTextField" || boolean(node, "AXProtectedContent") == Some(true)
}

unsafe fn scan(pid: i32, cancel: &Cancel) -> Result<View, String> {
    let sampled_at = Instant::now();
    let (app, window) = pilot::target(pid)?;
    AXUIElementSetMessagingTimeout(app.0, 0.06);
    let focus = attr(app.0, "AXFocusedUIElement");
    let focus_role = focus.as_ref().map(|f| string(f.0, "AXRole"));
    let selection = focus.as_ref().and_then(|f| {
        let range = attr(f.0, "AXSelectedTextRange")?;
        let mut out = [0isize; 2];
        // kAXValueCFRangeType
        (CFGetTypeID(range.0) == AXValueGetTypeID() && AXValueGetValue(range.0, 4, out.as_mut_ptr().cast()))
            .then_some(out)
    });
    let role = string(window.0, "AXRole");
    let modal = role == "AXSheet"
        || boolean(window.0, "AXModal") == Some(true)
        || matches!(string(window.0, "AXSubrole").as_str(), "AXDialog" | "AXSystemDialog");
    let mut queue = VecDeque::from([Owned(CFRetain(window.0))]);
    let mut controls = Vec::new();
    let start = Instant::now();
    let mut visited = 0usize;
    let mut partial = false;
    let mut seen_controls = 0usize;
    let mut seen_semantic = 0usize;
    let mut hasher = StructureHasher::new();
    hash_view_root(&mut hasher, pid, pilot::frame_of(window.0), modal);
    while let Some(node) = queue.pop_front() {
        cancel.check()?;
        if visited >= VIEW_SCAN_NODE_LIMIT || start.elapsed() > VIEW_SCAN_TIME_LIMIT {
            partial = true;
            break;
        }
        visited += 1;
        let role = string(node.0, "AXRole");
        let hidden = boolean(node.0, "AXHidden") == Some(true);
        let invisible = boolean(node.0, "AXVisible") == Some(false);
        let node_protected = protected(node.0);
        let enabled = boolean(node.0, "AXEnabled");
        let children = attr(node.0, "AXChildren");
        let child_count = children
            .as_ref()
            .filter(|list| CFGetTypeID(list.0) == CFArrayGetTypeID())
            .map(|list| msg_send![list.0, count])
            .unwrap_or(0);
        hash_tree_node(
            &mut hasher,
            &role,
            pilot::frame_of(node.0),
            enabled,
            node_protected,
            hidden,
            invisible,
            child_count,
        );
        if node_protected || hidden || invisible {
            continue;
        }
        if semantic_role(&role) {
            seen_semantic += 1;
        }
        if let Some(kind) = role_name(&role) {
            seen_controls += 1;
            let label = ["AXTitle", "AXDescription", "AXPlaceholderValue", "AXHelp"]
                .into_iter()
                .find_map(|key| {
                    string_value(node.0, key)
                        .filter(|v| !v.trim().is_empty() && v.chars().count() <= 64 && !v.chars().any(char::is_control))
                });
            let focused = focus.as_ref().is_some_and(|f| CFEqual(f.0, node.0));
            let checked = (role == "AXCheckBox").then(|| boolean(node.0, "AXValue")).flatten();
            hash_control(&mut hasher, kind, label.as_deref(), focused, checked);
            // Display capping is intentionally separate from scan completeness:
            // large Electron/Chromium windows can expose more than 160 controls
            // while still having a complete, trustworthy AX tree.
            if controls.len() < VIEW_CONTROL_DISPLAY_LIMIT {
                let mut item = json!({"类型":kind,"名称":label.as_deref().map(str::trim)});
                if enabled == Some(false) {
                    item["不可用"] = json!(true);
                }
                if role == "AXCheckBox" {
                    item["勾选"] = json!(boolean(node.0, "AXValue"));
                }
                if focused {
                    item["焦点"] = json!(true);
                }
                controls.push(item);
            }
            continue;
        }
        if matches!(role.as_str(), "AXStaticText" | "AXImage") {
            continue;
        }
        if let Some(list) = children
            && CFGetTypeID(list.0) == CFArrayGetTypeID()
        {
            let count: usize = msg_send![list.0, count];
            let room = VIEW_SCAN_NODE_LIMIT.saturating_sub(queue.len() + visited);
            let take = count.min(room);
            partial |= count > take;
            for i in 0..take {
                let child: Obj = msg_send![list.0,objectAtIndex:i];
                if !child.is_null() {
                    queue.push_back(Owned(CFRetain(child)));
                }
            }
        }
    }
    hash_view_tail(
        &mut hasher,
        visited,
        seen_controls,
        seen_semantic,
        partial,
        focus.is_some(),
        focus_role.as_deref(),
    );
    let summary = json!({
        "应用":navigation::running_name(pid),
        "弹窗":modal,
        "焦点类型":focus_role,
        "部分列表":partial,
        "控件数":seen_controls,
        "语义节点数":seen_semantic,
        "节点数":visited,
        "稳定":false,
        "可决策":false,
        "控件":controls
    })
    .to_string();
    let sparse = seen_semantic == 0;
    let view = View {
        selection,
        pid,
        window,
        focus,
        summary,
        nodes: visited,
        controls_count: seen_controls,
        semantic_count: seen_semantic,
        partial,
        stable: false,
        ready: false,
        sparse,
        snapshot: None,
        sampled_at,
        frame_mark: None,
        fingerprint: hasher.0,
    };
    if !view.still_current(pid, true, cancel)? {
        return Err("[BLOCKED_WINDOW_NOT_READY] 观察期间窗口或焦点改变，请重新观察".into());
    }
    Ok(view)
}
pub(in crate::native) fn read(pid: i32, cancel: &Cancel, wait: bool) -> Result<View, String> {
    read_window(pid, cancel, wait, Duration::ZERO)
}

fn launch_budget(tool: Option<&str>) -> Duration {
    match tool {
        Some("open_url" | "browser_search") => Duration::from_secs(20),
        Some(_) => Duration::from_secs(5),
        None => Duration::ZERO,
    }
}
fn read_window(pid: i32, cancel: &Cancel, wait: bool, launch_wait: Duration) -> Result<View, String> {
    cancel.check()?;
    // Only a settled failure is a real permission problem; a single probe can
    // misfire while focus switches or a new app builds its window tree.
    if !unsafe { settled() } {
        return Err("[BLOCKED_PERMISSION_AX] 需要辅助功能权限才能观察窗口".into());
    }
    unsafe { controls::awaken_accessibility(pid) };
    let start = Instant::now();
    let mut settle_started: Option<Instant> = None;
    loop {
        cancel.check()?;
        let view = objc2::rc::autoreleasepool(|_| unsafe { scan(pid, cancel) });
        let mut view = match &view {
            Err(e)
                if wait
                    && retryable_view_error(e)
                    && (start.elapsed() < VIEW_WINDOW_RETRY_BUDGET
                        // A splash screen can be visible before AX publishes a document.
                        // Only poll the original process. Never replay the launch.
                        || (e.contains("目标应用没有可操作的窗口") && start.elapsed() < launch_wait)) =>
            {
                std::thread::sleep(Duration::from_millis(70));
                continue;
            }
            _ => view?,
        };
        // Chromium/Electron trees are built asynchronously once an assistive
        // client appears. Give the tree one bounded settling window. A sparse
        // observation is provisional and never marks the view ready.
        let settle_started = *settle_started.get_or_insert_with(Instant::now);
        {
            unsafe { controls::awaken_accessibility(pid) };
            let mut previous = view.clone_for_settle();
            while settle_started.elapsed() < VIEW_STABILITY_BUDGET {
                cancel.check()?;
                std::thread::sleep(VIEW_POLL_INTERVAL);
                let retry = objc2::rc::autoreleasepool(|_| unsafe { scan(pid, cancel) });
                let Ok(candidate) = retry else { continue };
                // A sparse tree can repeat the same tiny shape while the target
                // app is still building its accessibility tree. Never settle on
                // it: keep polling until real controls appear or the bounded
                // window expires, then return the honest unstable view. The
                // same applies to a partial large tree: keep polling until two
                // complete identical snapshots agree.
                if !candidate.sparse && !candidate.partial && previous.is_stable_match(&candidate) {
                    view = candidate;
                    view.mark_settled(cancel)?;
                    break;
                }
                previous = candidate.clone_for_settle();
                view = candidate;
            }
        }
        if view.sparse {
            view.stable = false;
            view.ready = false;
        }
        // 浏览器从空窗口切到页面时，最后一次焦点复核也会短暂读不到窗口。
        let current = match view.still_current(pid, true, cancel) {
            Err(e) if wait && retryable_view_error(&e) && start.elapsed() < launch_wait => {
                std::thread::sleep(VIEW_POLL_INTERVAL);
                continue;
            }
            result => result?,
        };
        if !current {
            if wait && start.elapsed() < VIEW_WINDOW_RETRY_BUDGET.max(launch_wait) {
                std::thread::sleep(Duration::from_millis(70));
                continue;
            }
            return Err("[BLOCKED_WINDOW_NOT_READY] 观察期间窗口或焦点改变，请重新观察".into());
        }
        return Ok(view);
    }
}

// Wait for an asynchronous UI update. Poll the result, never the action.
pub(in crate::native) fn after(
    pid: i32,
    cancel: &Cancel,
    prior: Option<&View>,
    posted: bool,
    launch_tool: Option<&str>,
    expected: Option<&str>,
) -> Result<(View, bool), String> {
    let start = Instant::now();
    loop {
        if posted {
            std::thread::sleep(Duration::from_millis(60));
        }
        let view = read_window(
            pid,
            cancel,
            launch_tool.is_some() || !posted || start.elapsed() < Duration::from_millis(100),
            launch_budget(launch_tool).saturating_sub(start.elapsed()),
        )?;
        let changed = prior.is_some_and(|old| {
            old.selection != view.selection
                || old.fingerprint != view.fingerprint
                || old.nodes != view.nodes
                || old.controls_count != view.controls_count
                || old.summary != view.summary
                || !unsafe {
                    CFEqual(old.window.0, view.window.0) && same_element(old.focus.as_ref(), view.focus.as_ref())
                }
        });
        let ready = expected.map_or(changed, |text| view.matches_text(text));
        if !posted || ready || start.elapsed() >= Duration::from_millis(550) {
            return Ok((view, changed));
        }
    }
}

mod content;
pub(in crate::native) use content::*;
mod windows;
pub(in crate::native) use windows::*;
#[cfg(test)]
mod readout_tests;
