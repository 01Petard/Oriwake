// [INPUT]: controls.rs的公开与内部接口。
// [OUTPUT]: 验证 Ax、控件引用及扫描预算。
// [POS]: 仅在测试构建中编译，由 native/controls.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

#[test]
fn scan_budget_counts_unique_nodes_and_reuses_limits() {
    let mut budget = ScanBudget::new();
    let initial = budget.remaining_nodes();
    assert_eq!(initial, AX_SCAN_NODE_LIMIT);
    assert!(initial > 1619);
    assert_eq!(budget.admit_at(7, Duration::ZERO).unwrap(), ScanAdmission::Visit);
    assert_eq!(budget.admit_at(7, Duration::ZERO).unwrap(), ScanAdmission::Duplicate);
    assert_eq!(budget.remaining_nodes(), initial - 1);

    budget.limit = 2;
    assert_eq!(budget.admit_at(8, Duration::ZERO).unwrap(), ScanAdmission::Visit);
    assert_eq!(budget.remaining_nodes(), 0);
    // A duplicate seen before the limit is still a duplicate rather than
    // consuming a fresh node from a subsequent root scan.
    assert_eq!(budget.admit_at(7, Duration::ZERO).unwrap(), ScanAdmission::Duplicate);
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
            .admit_at(1, AX_SCAN_TIME_LIMIT.saturating_sub(Duration::from_millis(1)))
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
    assert_eq!(budget.admit_at(1, Duration::ZERO).unwrap(), ScanAdmission::Visit);
    budget.begin_attempt();
    assert_eq!(budget.admit_at(2, Duration::ZERO).unwrap(), ScanAdmission::Visit);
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
    assert_eq!(budget.admit_at(7, Duration::ZERO).unwrap(), ScanAdmission::Visit);
    assert_eq!(budget.nodes, 1);

    // The next lazy-tree attempt must revisit the same AX node; a stale
    // visited set would silently skip the whole tree.
    budget.begin_attempt();
    assert_eq!(budget.admit_at(7, Duration::ZERO).unwrap(), ScanAdmission::Visit);
    assert_eq!(budget.nodes, 2);
    assert_eq!(budget.attempts, 2);

    budget.begin_attempt();
    assert_eq!(budget.admit_at(8, Duration::ZERO).unwrap(), ScanAdmission::Visit);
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
        write_plan("AXTextField", Some(true), false, true, Some("已有草稿"), "新内容"),
        WritePlan::RejectExistingDraft
    );
}

#[test]
fn write_plan_accepts_only_verified_noop_or_empty_write_paths() {
    assert_eq!(
        write_plan("AXTextField", Some(true), false, true, Some("新内容"), "新内容"),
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
        write_plan("AXTextArea", Some(true), false, false, Some("已有草稿"), "新内容"),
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
        write_plan_for_owner("AXTextArea", Some(true), false, true, Some("旧草稿"), "新草稿", true),
        WritePlan::ReplaceOwnedDirect
    );
    assert_eq!(
        write_plan_for_owner("AXTextArea", Some(true), false, false, Some("旧草稿"), "新草稿", true),
        WritePlan::ReplaceOwnedPaste
    );
    assert_eq!(
        write_plan_for_owner("AXTextArea", Some(true), false, true, Some("旧草稿"), "新草稿", false),
        WritePlan::RejectExistingDraft
    );
    assert_eq!(
        write_plan_for_owner("AXTextArea", Some(true), false, true, Some(""), "新草稿", true),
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

mod readback;
use readback::readback;
