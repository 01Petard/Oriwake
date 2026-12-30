// [INPUT]: 字段身份与草稿指纹。
// [OUTPUT]: 选择安全写入路径并保护未知草稿。
// [POS]: 由 native/controls.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::native) enum OriginalTextState {
    Exact,
    Equivalent,
    Empty,
    Other,
}

pub(in crate::native) struct TextReadback {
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
    pub(in crate::native) exact_value: Option<String>,
    pub(in crate::native) exact_node: Option<Owned>,
    pub(in crate::native) exact_frame: Option<NSRect>,
    // True only when the exact evidence was tied back to the original target
    // by node identity, same-frame replacement provenance, or the original
    // focused element. Ledger ownership must never be recorded from a mere
    // window-wide text match.
    pub(in crate::native) exact_proven: bool,
}

/// Only an untouched, previously empty text field may receive the single
/// paste fallback, and only after a complete strict window scan proved there
/// was no exact replacement node, no protected content, no truncation and no
/// state change. Focus is rechecked by the caller immediately before paste.
#[cfg(test)]
pub(in crate::native) fn may_paste_after_strict_scan(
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
pub(in crate::native) fn readonly_paste_preconditions(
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
pub(in crate::native) enum WritePlan {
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

#[cfg(test)]
pub(in crate::native) fn write_plan(
    role: &str,
    enabled: Option<bool>,
    protected: bool,
    direct_write: bool,
    before: Option<&str>,
    target: &str,
) -> WritePlan {
    write_plan_for_owner(role, enabled, protected, direct_write, before, target, false)
}

pub(in crate::native) fn write_plan_for_owner(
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

pub(in crate::native) fn write_plan_error(plan: WritePlan) -> &'static str {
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
// Restarting Oriwake (or changing PID/window/field geometry) must lose ownership
// instead of guessing from history or content. Only identity and fingerprints
// are retained; draft bodies and user-entered text are never stored or logged.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::native) struct DraftFieldIdentity {
    pub(super) pid: i32,
    pub(super) window_identity: String,
    pub(super) field_identity: String,
    pub(super) frame: [u64; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DraftFingerprint {
    hash_a: u64,
    hash_b: u64,
    pub(super) chars: usize,
}

impl DraftFingerprint {
    pub(super) fn text(text: &str) -> Self {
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
    let values = [rect.origin.x, rect.origin.y, rect.size.width, rect.size.height];
    values
        .iter()
        .all(|value| value.is_finite())
        .then(|| values.map(|value| if value == 0. { 0 } else { value.to_bits() }))
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct OwnedDraft {
    pub(super) identity: DraftFieldIdentity,
    pub(super) fingerprint: DraftFingerprint,
    last_touch: u64,
}

pub(super) const DRAFT_LEDGER_CAPACITY: usize = 128;

pub(super) struct DraftLedger {
    pub(super) sequence: u64,
    pub(super) entries: Vec<OwnedDraft>,
}

impl DraftLedger {
    pub(super) fn new() -> Self {
        Self {
            sequence: 0,
            entries: Vec::new(),
        }
    }

    pub(super) fn owner_direct(&mut self, identity: &DraftFieldIdentity, fingerprint: DraftFingerprint) -> bool {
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

    pub(super) fn record(&mut self, identity: DraftFieldIdentity, fingerprint: DraftFingerprint) {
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

pub(super) fn ledger_owner(identity: &DraftFieldIdentity, value: &str) -> bool {
    let fingerprint = DraftFingerprint::text(value);
    draft_ledger()
        .lock()
        .is_ok_and(|mut ledger| ledger.owner_direct(identity, fingerprint))
}

pub(in crate::native) fn owned_identity(
    identity: Option<&DraftFieldIdentity>,
    value: &str,
) -> Option<DraftFieldIdentity> {
    identity
        .filter(|identity| !value.is_empty() && ledger_owner(identity, value))
        .cloned()
}

pub(super) fn record_readback_for_identity(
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
    let Some(value) = readback.exact_value.as_deref().filter(|value| !value.is_empty()) else {
        return;
    };
    ledger.record(identity, DraftFingerprint::text(value));
}

/// Register draft ownership only from the actual AXValue read back after a
/// confirmed write. The identity is rebuilt from the exact node and frame
/// returned by that readback, so a rich editor that replaces its AX node can
/// still be safely replaced later while a stale or requested identity cannot.
pub(in crate::native) unsafe fn record_owned_readback(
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
    if pilot::frame_of(node.0) != Some(frame) || !ax_text_role(&string(node.0, "AXRole")) || observe::protected(node.0)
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
pub(in crate::native) unsafe fn draft_field_identity(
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
    identity_part(&mut window_identity, "frame", &format!("{:?}", rect_key(window_frame)?));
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
            && current.as_ref().is_some_and(|current| CFEqual(current.0, window.0))
            && pilot::frame_of(window.0) == Some(window_frame)
    });
    let focus = attr(app, "AXFocusedUIElement");
    readback.focus_present = focus.is_some();
    readback.focus_role = focus.as_ref().map(|node| string(node.0, "AXRole")).unwrap_or_default();
    readback.focus_protected = focus.as_ref().is_some_and(|node| {
        string(node.0, "AXSubrole") == "AXSecureTextField" || boolean(node.0, "AXProtectedContent") == Some(true)
    });
    readback.focus_value_exact = focus.as_ref().is_some_and(|node| {
        !readback.focus_protected
            && ax_text_role(&readback.focus_role)
            && boolean(node.0, "AXEnabled") != Some(false)
            && string_value(node.0, "AXValue")
                .as_deref()
                .is_some_and(|actual| text_content_match(expected, actual, readback.focus_role == "AXTextArea").0)
            && CFEqual(focus_target.0, node.0)
    });
}

/// Success diagnostics for the direct original-node readback. No full-window
/// scan is performed, but the recorded metadata still distinguishes app,
/// window, focus, protection and exact-value evidence without logging text.
pub(in crate::native) unsafe fn original_exact_readback(
    pid: i32,
    app: Obj,
    window: Option<&Owned>,
    window_frame: NSRect,
    focus_target: &Owned,
    expected: &str,
) -> TextReadback {
    let original_value = string_value(focus_target.0, "AXValue").unwrap_or_default();
    let original_newline_adjusted =
        ax_text_role(&string(focus_target.0, "AXRole")) && newline_adjusted(expected, &original_value);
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
    populate_readback_context(&mut readback, pid, app, window, window_frame, focus_target, expected);
    readback
}

/// Shared, read-only confirmation path used by both the named-field AX writer
/// and the screen pilot. Fast original/focused readback stays first; a bounded
/// same-window scan catches rich editors that replace their focused node after
/// accepting a long write. Any uncertainty remains a failure for the caller.
pub(in crate::native) unsafe fn confirm_written_text(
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
    let original_newline_adjusted = ax_text_role(&original_role) && newline_adjusted(expected, &original_value);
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
        exact_matches: usize::from(text_content_match(expected, &original_value, original_role == "AXTextArea").0),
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
    populate_readback_context(&mut readback, pid, app, window, window_frame, focus_target, expected);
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

pub(in crate::native) fn record_text_readback(phase: &'static str, readback: &TextReadback) {
    let timing = crate::diagnostics::performance::Span::new("text_readback");
    timing.record(phase, readback_metrics(readback));
}

pub(in crate::native) fn readback_metrics(readback: &TextReadback) -> serde_json::Value {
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
