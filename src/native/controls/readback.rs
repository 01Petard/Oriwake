// [INPUT]: 预期文本及控件扫描结果。
// [OUTPUT]: 判定写入差异及读回来源。
// [POS]: 由 native/controls.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::native) enum FillMismatch {
    Exact,
    Unchanged,
    Prefix,
    UnknownNonEmpty,
    Empty,
    StateChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::native) struct FillResult {
    pub category: FillMismatch,
    pub expected_chars: usize,
    pub actual_chars: usize,
    pub expected_lines: usize,
    pub actual_lines: usize,
    pub first_diff: Option<usize>,
}

pub(in crate::native) const READBACK_SCAN_INTERVAL_MS: u64 = 180;
pub(in crate::native) const READBACK_EMPTY_PASTE_AT_MS: u64 = 700;
pub(in crate::native) const READBACK_DEADLINE_MS: u64 = 2500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::native) enum ReadbackScan {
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
pub(in crate::native) struct ReadbackSchedule {
    pub(super) scanning: bool,
    last_scan_ms: Option<u64>,
    pre_paste_scanned: bool,
    pub(super) final_scan_done: bool,
}

impl ReadbackSchedule {
    pub(in crate::native) fn decide(
        &mut self,
        category: FillMismatch,
        empty_original: bool,
        elapsed_ms: u64,
    ) -> ReadbackScan {
        self.decide_inner(category, empty_original, elapsed_ms)
    }

    pub(in crate::native) fn decide_after_paste(&mut self, category: FillMismatch, elapsed_ms: u64) -> ReadbackScan {
        // A paste is already the fallback action. Verification starts sticky:
        // rich editors may replace the focused node while the original node
        // temporarily continues to report its unchanged empty value. Never
        // request another pre-paste scan once paste has been submitted.
        self.scanning = true;
        self.decide_inner(category, false, elapsed_ms)
    }

    fn decide_inner(&mut self, category: FillMismatch, allow_pre_paste: bool, elapsed_ms: u64) -> ReadbackScan {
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

    pub(in crate::native) fn finish_scan(&mut self, elapsed_ms: u64) {
        self.last_scan_ms = Some(elapsed_ms);
        // A periodic scan that crossed the deadline is itself the required
        // final full-window scan; do not immediately scan the same window a
        // second time.
        if elapsed_ms >= READBACK_DEADLINE_MS {
            self.final_scan_done = true;
        }
    }

    pub(in crate::native) fn final_scan_done(&self) -> bool {
        self.final_scan_done
    }
}

pub(in crate::native) fn readback_elapsed_ms(start: Instant) -> u64 {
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
            (expected.chars().count() != actual.chars().count())
                .then(|| expected.chars().zip(actual.chars()).take_while(|(a, b)| a == b).count())
        })
}

/// Return whether a target control preserved all expected content. Rich
/// editors such as Codex may insert paragraph breaks around autolinked URLs
/// after accepting a plain/markdown paste. For an AXTextArea only, accept a
/// target that added line breaks when every non-newline character remains
/// byte-for-byte identical and in the same order. Removing content, changing
/// spaces/tabs/punctuation, or dropping a line break is never accepted.
pub(in crate::native) fn text_content_match(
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

pub(super) fn newline_adjusted(expected: &str, actual: &str) -> bool {
    expected != actual && text_content_match(expected, actual, true).1
}

/// Compare editable text without trimming, whitespace folding or case
/// changes. The returned metadata never contains the field contents.
pub(in crate::native) fn classify_fill(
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
pub(in crate::native) fn ax_text_role(role: &str) -> bool {
    matches!(role, "AXTextField" | "AXSearchField" | "AXTextArea")
}

pub(in crate::native) struct ScannedTextNode {
    pub node: Option<Owned>,
    pub frame: Option<NSRect>,
    pub role: String,
    pub protected: bool,
    pub enabled: bool,
    pub available: bool,
    pub value: Option<String>,
    #[cfg(test)]
    pub(super) test_node: Option<u64>,
}

pub(in crate::native) struct WindowContentMatch {
    pub matches: usize,
    pub adjusted: bool,
    pub value: Option<String>,
    pub node: Option<Owned>,
    pub frame: Option<NSRect>,
    pub target_confirmed: bool,
}

pub(in crate::native) struct WindowTextScan {
    pub app_foreground: bool,
    pub window_unchanged: bool,
    pub complete: bool,
    pub protected_seen: bool,
    pub nodes: usize,
    pub candidates: Vec<ScannedTextNode>,
}

#[derive(Clone, Copy)]
pub(super) enum NodeToken<'a> {
    Ax(&'a Owned),
    #[cfg(test)]
    Test(u64),
}

#[derive(Clone, Copy)]
pub(super) struct WindowMatchProvenance<'a> {
    pub(super) original: Option<NodeToken<'a>>,
    pub(super) original_frame: Option<NSRect>,
    pub(super) original_role: &'a str,
    pub(super) target_focus: Option<NodeToken<'a>>,
    pub(super) current_focus: Option<NodeToken<'a>>,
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
pub(super) fn window_content_matches(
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
        let matched = ax_text_role(&node.role) && node.enabled && node.available && !node.protected && {
            let (ok, adjusted) = text_content_match(expected, value, node.role == "AXTextArea");
            newline_adjusted |= adjusted;
            ok
        };
        if matched {
            matches += 1;
            if matches == 1 {
                first_value = Some(value.to_owned());
                first_node = node.node.as_ref().map(|node| Owned(unsafe { CFRetain(node.0) }));
                first_frame = node.frame;
            }
            let same_original = target.original.is_some_and(|original| scanned_node_is(node, original));
            let same_frame = target.original_frame.zip(node.frame).is_some_and(|(a, b)| a == b);
            let same_role = target.original_role == node.role;
            let same_known_focus = target.target_focus.is_some_and(|focus| scanned_node_is(node, focus))
                || target.current_focus.is_some_and(|focus| scanned_node_is(node, focus));
            // A replacement node is accepted only at the original geometry,
            // with the original role. If the old AX node still exists and
            // exposes a different value, the replacement must also be the
            // known focused target so a second control at the same frame can
            // never spoof a successful write.
            let replacement = !same_original && same_role && same_frame && (!original_present || same_known_focus);
            if same_original || replacement {
                target_matches += 1;
                if target_matches == 1 {
                    target_value = Some(value.to_owned());
                    target_node = node.node.as_ref().map(|node| Owned(unsafe { CFRetain(node.0) }));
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
        if target_matches == 1 { target_value } else { first_value }
    } else {
        None
    };
    let selected_node = if target_confirmed {
        if target_matches == 1 { target_node } else { first_node }
    } else {
        None
    };
    let selected_frame = if target_confirmed {
        if target_matches == 1 { target_frame } else { first_frame }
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

#[cfg(test)]
pub(in crate::native) fn window_text_confirms(expected: &str, scan: &WindowTextScan) -> bool {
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

pub(super) fn window_context_valid(scan: &WindowTextScan) -> bool {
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
pub(in crate::native) unsafe fn replacement_window_readback(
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
        if string(node.0, "AXSubrole") == "AXSecureTextField" || boolean(node.0, "AXProtectedContent") == Some(true) {
            protected_seen = true;
            continue;
        }
        if boolean(node.0, "AXHidden") == Some(true) || boolean(node.0, "AXVisible") == Some(false) {
            continue;
        }
        let role = string(node.0, "AXRole");
        if ax_text_role(&role) {
            let enabled = boolean(node.0, "AXEnabled") != Some(false);
            let available =
                enabled && boolean(node.0, "AXHidden") != Some(true) && boolean(node.0, "AXVisible") != Some(false);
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
