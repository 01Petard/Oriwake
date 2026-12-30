// [INPUT]: 模拟正文和控件树。
// [OUTPUT]: 验证内容稳定性及截断条件。
// [POS]: 仅在测试构建中编译，由 native/controls/observe.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
fn stable_readout(items: &[&str]) -> Readout {
    let mut readout = Readout::default();
    readout.stable = true;
    readout.semantic_nodes = 1;
    readout.structure_trusted = true;
    for (index, item) in items.iter().enumerate() {
        readout.push(item, [index as f64; 4]);
    }
    readout
}
#[test]
fn verification_requires_unique_exact_complete_evidence() {
    let mut r = stable_readout(&[]);
    r.push_expected("176716", [0.; 4], Some("176716"));
    assert!(!r.verifies("1767"));
    assert!(!r.verifies("计算器"));
    assert!(r.verifies("176716"));
    r.push_expected("176716", [1.; 4], Some("176716"));
    assert!(!r.verifies("176716"));
    r.items.pop();
    r.partial = true;
    assert!(!r.verifies("176716"));
}
#[test]
fn readout_bounds_unicode_without_claiming_an_incomplete_scan() {
    let mut readout = Readout::default();
    readout.stable = true;
    readout.structure_trusted = true;
    readout.push("", [0.; 4]);
    assert!(readout.items.is_empty());
    for _ in 0..60 {
        readout.push(&"中".repeat(201), [0.; 4]);
    }
    assert_eq!(readout.chars, crate::task::READ_TEXT_MAX);
    assert_eq!(readout.items.len(), 15);
    assert!(!readout.partial);
    assert_eq!(readout.text_count, 60);
    assert!(readout.items.len() < readout.text_count);
    assert_eq!(readout.items[0]["文字"].as_str().unwrap().chars().count(), 201);
}

#[test]
fn readout_item_can_hold_the_full_shared_read_limit() {
    let mut readout = Readout::default();
    readout.stable = true;
    readout.structure_trusted = true;
    let text = "字".repeat(crate::task::READ_TEXT_MAX);
    readout.push_expected(&text, [0.; 4], Some(&text));
    assert_eq!(readout.chars, crate::task::READ_TEXT_MAX);
    assert!(!readout.partial);
    assert!(readout.verifies(&text));
}

#[test]
fn verification_uses_complete_scan_beyond_display_truncation() {
    let mut readout = Readout::default();
    readout.stable = true;
    readout.structure_trusted = true;
    for index in 0..60 {
        readout.push_expected(
            &format!("页面文字-{index}"),
            [index as f64; 4],
            Some("唯一结果在第 49 项之后"),
        );
    }
    assert_eq!(readout.items.len(), 48);
    assert_eq!(readout.text_count, 60);
    assert!(!readout.partial);
    readout.push_expected("唯一结果在第 49 项之后", [60.; 4], Some("唯一结果在第 49 项之后"));
    assert!(readout.items.len() <= 48);
    assert!(readout.verifies("唯一结果在第 49 项之后"));
}

#[test]
fn duplicate_expected_text_beyond_display_prefix_cannot_verify() {
    let mut readout = Readout::default();
    readout.stable = true;
    readout.structure_trusted = true;
    for index in 0..60 {
        let text = if index == 50 || index == 55 {
            "唯一结果"
        } else {
            &format!("页面文字-{index}")
        };
        readout.push_expected(text, [index as f64; 4], Some("唯一结果"));
    }
    assert_eq!(readout.expected_matches, 2);
    assert!(!readout.verifies("唯一结果"));
}

#[test]
fn hidden_tail_change_breaks_stability_shape() {
    let mut first = Readout::default();
    let mut changed = Readout::default();
    first.structure_trusted = true;
    changed.structure_trusted = true;
    for index in 0..60 {
        let text = format!("页面文字-{index}");
        first.push(&text, [index as f64; 4]);
        changed.push(
            &if index == 59 {
                "尾部文字已改变".to_string()
            } else {
                text
            },
            [index as f64; 4],
        );
    }
    assert_eq!(first.items, changed.items);
    assert_ne!(first.fingerprint, changed.fingerprint);
    assert!(!first.same_shape(&changed));
}

#[test]
fn partial_unstable_and_empty_scans_never_verify() {
    let mut partial = stable_readout(&[]);
    partial.push_expected("结果", [0.; 4], Some("结果"));
    partial.partial = true;
    assert!(!partial.verifies("结果"));

    let mut unstable = stable_readout(&[]);
    unstable.push_expected("结果", [0.; 4], Some("结果"));
    unstable.stable = false;
    assert!(!unstable.verifies("结果"));

    let empty = stable_readout(&[]);
    assert!(!empty.verifies("结果"));
}

#[test]
fn content_state_distinguishes_partial_unstable_empty_and_text() {
    let mut partial = stable_readout(&["一段文字"]);
    partial.partial = true;
    assert_eq!(partial.state(), ContentState::Partial);

    let mut unstable = stable_readout(&["一段文字"]);
    unstable.stable = false;
    assert_eq!(unstable.state(), ContentState::Unstable);

    let empty = stable_readout(&[]);
    assert_eq!(empty.state(), ContentState::CompleteEmpty);

    let text = stable_readout(&["一段文字"]);
    assert_eq!(text.state(), ContentState::CompleteText);
}

#[test]
fn incomplete_observation_states_return_a_terminal_block() {
    assert_eq!(content_terminal_block(ContentState::CompleteEmpty), None);
    assert_eq!(content_terminal_block(ContentState::CompleteText), None);
    for state in [ContentState::Partial, ContentState::Incomplete, ContentState::Unstable] {
        let block = content_terminal_block(state).expect("incomplete state must block");
        assert_eq!(block, super::OBSERVATION_INCOMPLETE);
        assert!(block.starts_with("[BLOCKED_OBSERVATION_INCOMPLETE]"));
    }
}

#[test]
fn stable_shape_requires_identical_content_and_bounds() {
    let first = stable_readout(&["同样文字"]);
    let same = stable_readout(&["同样文字"]);
    assert!(first.same_shape(&same));

    let changed_content = stable_readout(&["另一段文字"]);
    assert!(!first.same_shape(&changed_content));

    let changed_bounds = readout_with_bounds("同样文字", [9.; 4]);
    assert!(!first.same_shape(&changed_bounds));

    let mut changed_nodes = stable_readout(&["同样文字"]);
    changed_nodes.nodes = first.nodes + 1;
    assert!(!first.same_shape(&changed_nodes));
}

fn readout_with_bounds(text: &str, bounds: [f64; 4]) -> Readout {
    let mut readout = Readout::default();
    readout.stable = true;
    readout.semantic_nodes = 1;
    readout.structure_trusted = true;
    readout.push(text, bounds);
    readout
}

#[test]
fn stability_rejects_a_matching_but_unstable_or_empty_readout() {
    let mut unstable = stable_readout(&["176716"]);
    unstable.stable = false;
    assert!(!unstable.verifies("176716"));

    let mut empty = stable_readout(&[]);
    empty.stable = true;
    assert!(!empty.verifies("176716"));
    empty.partial = true;
    assert!(!empty.verifies("176716"));
}

#[test]
fn control_free_tree_never_becomes_complete_empty() {
    let cancel = Cancel::default();
    let clock = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
    let pause_clock = clock.clone();
    let (readout, state) = stabilize_content(
        &cancel,
        CONTENT_STABILITY_BUDGET,
        || clock.get(),
        || Ok(content_readout_without_controls(Vec::new(), 10)),
        |delay| {
            pause_clock.set(pause_clock.get() + delay);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(state, ContentState::Incomplete);
    assert!(!readout.stable);
    assert!(!readout.verifies("任何结果"));
    assert!(clock.get() >= CONTENT_STABILITY_BUDGET);
}

#[test]
fn semantic_structure_can_settle_as_complete_empty_but_empty_groups_cannot() {
    let cancel = Cancel::default();
    let clock = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
    let pause_clock = clock.clone();
    let (_, large_state) = stabilize_content(
        &cancel,
        CONTENT_STABILITY_BUDGET,
        || clock.get(),
        || Ok(content_readout_without_controls(Vec::new(), 32)),
        |delay| {
            pause_clock.set(pause_clock.get() + delay);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(large_state, ContentState::Incomplete);

    let clock = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
    let pause_clock = clock.clone();
    let (_, empty_state) = stabilize_content(
        &cancel,
        CONTENT_STABILITY_BUDGET,
        || clock.get(),
        || Ok(content_readout(Vec::new(), 10)),
        |delay| {
            pause_clock.set(pause_clock.get() + delay);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(empty_state, ContentState::CompleteEmpty);

    let clock = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
    let pause_clock = clock.clone();
    let (_, named_state) = stabilize_content(
        &cancel,
        CONTENT_STABILITY_BUDGET,
        || clock.get(),
        || Ok(content_readout(Vec::new(), 10)),
        |delay| {
            pause_clock.set(pause_clock.get() + delay);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(named_state, ContentState::CompleteEmpty);
}

#[test]
fn structure_evidence_changes_break_content_shape() {
    let first = content_readout(Vec::new(), 10);
    let mut changed = content_readout(Vec::new(), 10);
    changed.controls_count = 2;
    changed.semantic_nodes = 2;
    changed.structure_trusted = structure_trusted(changed.semantic_nodes);
    assert!(!first.same_shape(&changed));
}

#[test]
fn sparse_readout_reports_incomplete_state() {
    let mut readout = content_readout_without_controls(Vec::new(), 10);
    readout.stable = true;
    assert_eq!(readout.state(), ContentState::Incomplete);
    assert!(!readout.verifies("任何结果"));
    assert_eq!(ContentState::Incomplete.as_str(), "incomplete");
}

#[test]
fn empty_tree_can_grow_text_before_the_empty_stability_window() {
    let cancel = Cancel::default();
    let ticks = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let snapshot_ticks = ticks.clone();
    let (readout, state) = stabilize_content(
        &cancel,
        CONTENT_STABILITY_BUDGET,
        || Duration::from_millis(ticks.get() * 55),
        || {
            let next = snapshot_ticks.get() + 1;
            snapshot_ticks.set(next);
            let mut out = content_readout(Vec::new(), 3);
            if next >= 3 {
                out.push("编程资料", [0., 0., 10., 10.], Some("编程资料"));
            }
            Ok(out)
        },
        |_| {
            ticks.set(ticks.get() + 1);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(state, ContentState::CompleteText);
    assert!(readout.stable);
    assert!(readout.verifies("编程资料"));
}

#[test]
fn truly_empty_tree_settles_only_after_the_short_stability_window() {
    let cancel = Cancel::default();
    let clock = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
    let pause_clock = clock.clone();
    let (readout, state) = stabilize_content(
        &cancel,
        CONTENT_STABILITY_BUDGET,
        || clock.get(),
        || Ok(content_readout(Vec::new(), 3)),
        |delay| {
            pause_clock.set(pause_clock.get() + delay);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(state, ContentState::CompleteEmpty);
    assert!(readout.stable);
    assert!(clock.get() >= CONTENT_EMPTY_STABLE_WINDOW);
}

#[test]
fn content_timeout_remains_unstable_and_never_verifies_text() {
    let cancel = Cancel::default();
    let clock = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
    let pause_clock = clock.clone();
    let n = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let snapshot_n = n.clone();
    let (readout, state) = stabilize_content(
        &cancel,
        CONTENT_STABILITY_BUDGET,
        || clock.get(),
        || {
            let next = snapshot_n.get() + 1;
            snapshot_n.set(next);
            // Alternating node counts keep the shape from settling.
            let mut out = content_readout(Vec::new(), next);
            out.push("结果", [0., 0., 1., 1.], Some("结果"));
            Ok(out)
        },
        |delay| {
            pause_clock.set(pause_clock.get() + delay);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(state, ContentState::Unstable);
    assert!(!readout.stable);
    assert!(!readout.verifies("结果"));
}

#[test]
fn growing_empty_subtrees_are_not_stable_empty_evidence() {
    let cancel = Cancel::default();
    let clock = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
    let pause_clock = clock.clone();
    let n = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let snapshot_n = n.clone();
    let (readout, state) = stabilize_content(
        &cancel,
        CONTENT_STABILITY_BUDGET,
        || clock.get(),
        || {
            let next = snapshot_n.get() + 2;
            snapshot_n.set(next);
            Ok(content_readout(Vec::new(), next))
        },
        |delay| {
            pause_clock.set(pause_clock.get() + delay);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(state, ContentState::Unstable);
    assert!(!readout.stable);
    assert!(!readout.verifies("任何结果"));
}

#[test]
fn content_stabilization_honors_cancellation() {
    let cancel = Cancel::default();
    cancel.stop();
    let error = stabilize_content(
        &cancel,
        CONTENT_STABILITY_BUDGET,
        || Duration::ZERO,
        || Ok(content_readout(Vec::new(), 1)),
        |_| Ok(()),
    )
    .unwrap_err();
    assert_eq!(error, "已取消");
}

fn content_readout(items: Vec<serde_json::Value>, nodes: usize) -> ContentReadout {
    let mut readout = ContentReadout {
        items: Vec::new(),
        chars: 0,
        nodes,
        controls_count: 1,
        semantic_nodes: 1,
        structure_trusted: true,
        text_count: 0,
        fingerprint: 0xcbf29ce484222325,
        expected_matches: 0,
        verified_expected: None,
        partial: false,
        display_truncated: false,
        stable: false,
    };
    for item in items {
        if let Some(text) = item["文字"].as_str() {
            let bounds = item["范围"].as_array().map_or([0.; 4], |values| {
                let mut out = [0.; 4];
                for (slot, value) in out.iter_mut().zip(values) {
                    *slot = value.as_f64().unwrap_or_default();
                }
                out
            });
            readout.push(text, bounds, None);
        }
    }
    readout
}

fn content_readout_without_controls(items: Vec<serde_json::Value>, nodes: usize) -> ContentReadout {
    let mut readout = content_readout(items, nodes);
    readout.controls_count = 0;
    readout.semantic_nodes = 0;
    readout.structure_trusted = structure_trusted(0);
    readout
}

#[test]
fn off_window_and_zero_size_text_are_excluded() {
    let window = NSRect::new(NSPoint::new(100., 100.), NSSize::new(200., 200.));
    assert!(!contains(
        window,
        NSRect::new(NSPoint::new(290., 150.), NSSize::new(50., 50.))
    ));
    assert!(!contains(window, NSRect::default()));
    assert!(!contains(
        window,
        NSRect::new(NSPoint::new(0., 0.), NSSize::new(50., 50.))
    ));
    assert!(contains(
        window,
        NSRect::new(NSPoint::new(150., 150.), NSSize::new(50., 50.))
    ));
}

#[test]
fn only_window_readiness_errors_are_retryable() {
    for tool in ["open_url", "browser_search"] {
        assert!(launch_budget(Some(tool)) > Duration::from_secs(10));
    }
    assert_eq!(launch_budget(Some("open_app")), Duration::from_secs(5));
    assert!(launch_budget(None).is_zero());
    assert!(retryable_view_error(
        "[BLOCKED_WINDOW_NOT_READY] 目标应用没有可操作的窗口"
    ));
    assert!(!retryable_view_error("[BLOCKED_APP_NOT_FOUND] 目标应用已退出"));
    assert!(!retryable_view_error("[BLOCKED_PERMISSION_AX] 需要辅助功能权限"));
}

#[test]
fn transient_ax_window_failure_keeps_the_cg_window_and_warns_against_relaunch() {
    let listed = unavailable_ax_windows_message(true, false);
    assert!(listed.contains("存在可见窗口"));
    assert!(listed.contains("不要重复打开应用"));

    let switching = unavailable_ax_windows_message(true, true);
    assert!(retryable_view_error(&switching));
    assert!(switching.contains("请稍后重试切换窗口"));
    assert!(switching.contains("不要重复打开应用"));

    let absent = unavailable_ax_windows_message(false, true);
    assert!(retryable_view_error(&absent));
    assert!(absent.contains("没有可访问的窗口列表"));
    assert!(!absent.contains("存在可见窗口"));
}
