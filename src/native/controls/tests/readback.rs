// [INPUT]: 合成节点和读回序列。
// [OUTPUT]: 验证粘贴时序与目标归属。
// [POS]: 仅在测试构建中编译，由 native/controls/tests.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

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

pub(super) fn readback() -> TextReadback {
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
    assert_eq!(schedule.decide(FillMismatch::Unchanged, true, 699), ReadbackScan::None);
    assert_eq!(
        schedule.decide(FillMismatch::Unchanged, true, 700),
        ReadbackScan::PrePaste
    );
    schedule.finish_scan(700);

    assert_eq!(schedule.decide(FillMismatch::Unchanged, true, 701), ReadbackScan::None);
    assert_eq!(
        schedule.decide(FillMismatch::Unchanged, true, 880),
        ReadbackScan::Periodic,
        "an unchanged original node after PrePaste must stay sticky"
    );
    schedule.finish_scan(880);
    for elapsed in (881..READBACK_DEADLINE_MS).step_by(40) {
        let decision = schedule.decide(FillMismatch::Unchanged, true, elapsed);
        assert_ne!(decision, ReadbackScan::PrePaste, "PrePaste must be requested only once");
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

fn node(role: &str, _editable: bool, enabled: bool, available: bool, value: Option<&str>) -> ScannedTextNode {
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

    for value in [None, Some(""), Some("完整"), Some("完整资料（部分）"), Some("不同内容")] {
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
