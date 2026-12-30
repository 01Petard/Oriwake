// [INPUT]: 动作租约和受保护字段。
// [OUTPUT]: 验证写入拒绝与回执状态。
// [POS]: 由 native/workflow/reliability_tests.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
#[test]
fn unverified_actions_block_further_mutations_before_native_calls() {
    let mut b = bridge();
    b.pending = true;
    assert!(
        b.call("key_press", &json!({"key":"return"}), &Cancel::default())
            .unwrap_err()
            .contains("结果待核实")
    );
    assert!(b.pending);
}
#[test]
fn deterministic_validation_failures_do_not_mark_actions_pending() {
    let mut b = bridge();
    for (name, args) in [
        ("ui_type", json!({"label":"输入框","text":""})),
        (
            "ui_type",
            json!({"label":"输入框","text":"字".repeat(crate::task::AGENT_EDIT_TEXT_MAX + 1)}),
        ),
        ("ui_type", json!({"label":"","text":"内容"})),
        ("ui_click", json!({"label":"bad\u{0007}label"})),
        ("ui_check", json!({"label":"复选框","checked":"true"})),
        (
            "ui_sequence",
            json!([
                {"op":"type","label":"输入框","text":"第一行\n第二行"},
                {"op":"wait","label":"结果"}
            ]),
        ),
        ("type_text", json!({"text":""})),
        ("type_text", json!({"text":"bad\u{0007}text"})),
        ("key_press", json!({"key":"not-a-key"})),
    ] {
        assert!(b.call(name, &args, &Cancel::default()).is_err());
        assert!(!b.pending, "{name} validation failure polluted pending state");
        assert_eq!(
            b.last_call_dispatched, false,
            "{name} incorrectly reported native dispatch on validation failure"
        );
    }
}

#[test]
fn deterministic_validation_precedes_the_screen_lock_guard() {
    let mut b = bridge();
    b.screen_lock_probe = || panic!("malformed request reached the screen lock guard");
    for (name, args, expected) in [
        ("calculator_compute", json!({"expression":"not a calculation"}), "算式"),
        (
            "calculator_compute",
            json!({"expression":"1+2","expected_previous":7}),
            "expected_previous",
        ),
        ("browser_search", json!({"query":""}), "缺少搜索关键词"),
        (
            "browser_search",
            json!({"query":"小傅哥 编程资料，保存到桌面"}),
            "query 混入",
        ),
        ("screen_read", json!({"content_only":"true"}), "content_only"),
        ("ui_inspect", json!({"read_content":"true"}), "read_content"),
        ("ui_click", json!({"label":""}), "缺少控件名称"),
        ("ui_type", json!({"label":"输入框","text":""}), "编辑区文本"),
        ("ui_scroll", json!({"lines":0,"read_content":true}), "滚动行数"),
        ("screen_task", json!({"goal":""}), "缺少操作目标"),
    ] {
        let error = b.call(name, &args, &Cancel::default()).unwrap_err();
        assert!(
            !error.starts_with("[BLOCKED_SCREEN_LOCKED]"),
            "{name} validation failure was disguised as a locked screen: {error}"
        );
        assert!(
            error.contains(expected),
            "{name} returned an unexpected validation error: {error}"
        );
        assert!(!b.pending, "{name} validation failure polluted pending state");
        assert!(
            !b.last_call_dispatched,
            "{name} validation failure reported native dispatch"
        );
        assert_eq!(b.screen_reads, 0);
        assert_eq!(b.screen_tasks, 0);
    }
}

#[test]
fn valid_desktop_calls_stop_at_the_screen_lock_guard_without_side_effects() {
    let mut b = bridge();
    b.screen_lock_probe = || true;
    for (name, args) in [
        ("list_running_apps", json!({})),
        ("calculator_compute", json!({"expression":"1+2"})),
        ("browser_search", json!({"query":"小傅哥 编程资料"})),
        ("screen_read", json!({"content_only":true})),
        ("ui_click", json!({"label":"输入框"})),
        ("ui_type", json!({"label":"输入框","text":"资料"})),
        ("ui_scroll", json!({"lines":-3,"read_content":true})),
        ("screen_task", json!({"goal":"读取当前窗口文字"})),
    ] {
        let error = b.call(name, &args, &Cancel::default()).unwrap_err();
        assert!(
            error.starts_with("[BLOCKED_SCREEN_LOCKED]"),
            "{name} bypassed the screen lock guard: {error}"
        );
        assert!(!b.pending, "{name} polluted pending state while locked");
        assert!(!b.last_call_dispatched, "{name} reported native dispatch while locked");
        assert_eq!(b.screen_reads, 0);
        assert_eq!(b.screen_tasks, 0);
    }
}

#[test]
fn pre_dispatch_native_failures_do_not_mark_actions_pending() {
    let mut b = bridge();
    // pid 0 cannot locate a target app. Both validation and the native
    // target check happen before any AX/CG mutation boundary.
    for (name, args) in [
        ("type_text", json!({"text":"不会提交"})),
        ("ui_scroll", json!({"lines":-3})),
        ("key_press", json!({"key":"return"})),
    ] {
        assert!(b.call(name, &args, &Cancel::default()).is_err());
        assert!(!b.pending, "{name} marked pending before dispatch");
        assert!(!b.last_call_dispatched);
    }
}

#[test]
fn write_protection_categories_are_recognized_and_normal_errors_pass_through() {
    assert!(write_protection_reason(crate::harness::WRITE_PROTECTION_BLOCK).is_some());
    assert!(write_protection_reason(&format!("{} 后续说明", crate::harness::WRITE_PROTECTION_BLOCK)).is_some());
    assert!(write_protection_reason("工具说明含 [BLOCKED_WRITE_PROTECTION] 但不是首行").is_none());
    assert!(write_protection_reason("控件不存在").is_none());
    assert!(write_protection_reason("按钮已禁用").is_none());

    for marker in [
        "该字段受保护，无法填写",
        "目标字段已有未知草稿，拒绝覆盖",
        "窗口中发现受保护字段，拒绝自动填写",
        "窗口中发现受保护字段，拒绝自动粘贴",
        "当前为受保护字段，已暂停看屏操作",
        "不能操作受保护字段",
    ] {
        assert!(raw_write_protection_reason(marker).is_some(), "{marker}");
        assert!(
            raw_write_protection_reason(&format!("{marker}\n窗口观察：字段详情")).is_some(),
            "first-line marker with follow-up was missed: {marker}"
        );
        assert!(
            raw_write_protection_reason(&format!("窗口观察：\n{marker}")).is_none(),
            "marker in a later line must not trip the barrier: {marker}"
        );
        assert!(
            browser_search_abort(&format!("{marker}\n页面不可读")),
            "browser search degraded past a safety marker: {marker}"
        );
    }
}

#[test]
fn write_protection_is_a_task_level_barrier_for_every_tool() {
    let calls = [
        ("screen_task", json!({"goal":"读取当前窗口文字"})),
        ("type_text", json!({"text":"绕过写入"})),
        ("key_press", json!({"key":"return"})),
        ("ui_type", json!({"label":"输入框","text":"绕过写入"})),
        (
            "ui_sequence",
            json!({"steps":[{"op":"type","label":"输入框","text":"绕过写入"},{"op":"wait","label":"结果"}]}),
        ),
        ("ui_check", json!({"label":"复选框","checked":true})),
        ("ui_click", json!({"label":"输入框"})),
        ("ui_inspect", json!({})),
        ("ui_find", json!({"label":"输入框"})),
        ("ui_wait", json!({"label":"结果"})),
        ("screen_read", json!({})),
        ("list_windows", json!({})),
        ("find_apps", json!({"keyword":"TextEdit"})),
        ("web_search", json!({"query":"资料"})),
        ("read_page", json!({"url":"https://example.com"})),
        ("list_folder", json!({"path":"/private/tmp"})),
        ("find_files", json!({"path":"/private/tmp","pattern":"*.txt"})),
        ("calculator_compute", json!({"expression":"1+1"})),
    ];
    for (name, args) in calls {
        let mut b = bridge();
        b.write_protection = Some(WRITE_PROTECTION_CATEGORY);
        // Reaching this probe would mean the barrier was checked after the
        // environment/native boundary. It must be impossible for all tools.
        b.screen_lock_probe = || panic!("blocked call reached lock-screen probe");
        let error = b
            .call(name, &args, &Cancel::default())
            .expect_err("tool bypassed write protection");
        assert!(error.starts_with("[BLOCKED_WRITE_PROTECTION]"), "{name}: {error}");
        assert_eq!(b.screen_tasks, 0, "{name} consumed screen_task budget");
        assert_eq!(b.screen_reads, 0, "{name} consumed screen_read budget");
        assert!(!b.pending, "{name} marked action pending");
        assert!(
            !b.last_call_dispatched,
            "{name} reported native dispatch despite barrier"
        );
        assert_eq!(
            b.write_protection,
            Some(WRITE_PROTECTION_CATEGORY),
            "{name} cleared the task-level barrier"
        );
    }
}

#[test]
fn write_protection_blocks_read_only_tools_before_dispatch() {
    let mut b = bridge();
    b.write_protection = Some(WRITE_PROTECTION_CATEGORY);
    b.screen_lock_probe = || panic!("read-only call reached native guard");
    let result = b.call("list_folder", &json!({"path":"/private/tmp"}), &Cancel::default());
    assert_eq!(result, Err(crate::harness::WRITE_PROTECTION_BLOCK.into()));
    assert_eq!(b.write_protection, Some(WRITE_PROTECTION_CATEGORY));
    assert_eq!(b.screen_reads, 0);
    assert_eq!(b.screen_tasks, 0);
}

#[test]
fn write_protection_precedes_pending_but_not_deterministic_validation() {
    let mut b = bridge();
    b.write_protection = Some(WRITE_PROTECTION_CATEGORY);
    b.pending = true;
    let error = b
        .call("type_text", &json!({"text":"绕过"}), &Cancel::default())
        .unwrap_err();
    assert!(error.starts_with("[BLOCKED_WRITE_PROTECTION]"), "{error}");
    assert!(!b.last_call_dispatched);

    let error = b
        .call("type_text", &json!({"text":""}), &Cancel::default())
        .unwrap_err();
    assert!(error.contains("文本需为"), "{error}");
    assert!(!error.starts_with("[BLOCKED_WRITE_PROTECTION]"));
}

#[test]
fn write_protection_precedes_repeat_breaker_and_budget_paths() {
    let mut b = bridge();
    b.write_protection = Some(WRITE_PROTECTION_CATEGORY);
    let call = ("ui_click", json!({"label":"输入框"}));
    b.failures.insert(format!("{}·{}", call.0, call.1), 2);
    b.screen_reads = 8;
    b.screen_tasks = 4;
    b.screen_lock_probe = || panic!("blocked call reached a later guard");

    assert_eq!(
        b.call(call.0, &call.1, &Cancel::default()),
        Err(crate::harness::WRITE_PROTECTION_BLOCK.into())
    );
    assert_eq!(
        b.call("screen_read", &json!({"content_only":true}), &Cancel::default()),
        Err(crate::harness::WRITE_PROTECTION_BLOCK.into())
    );
    assert_eq!(
        b.call("screen_task", &json!({"goal":"观察结果"}), &Cancel::default()),
        Err(crate::harness::WRITE_PROTECTION_BLOCK.into())
    );
    assert_eq!(b.screen_reads, 8);
    assert_eq!(b.screen_tasks, 4);
    assert!(!b.last_call_dispatched);
}

#[test]
fn window_fallback_requires_an_explicit_boolean() {
    let strict = prepare_call("screen_read", &json!({"content_only":true}), None).unwrap();
    assert!(!strict.screen_window_fallback);
    let opted_in = prepare_call(
        "screen_read",
        &json!({"content_only":true,"fallback_to_window":true}),
        None,
    )
    .unwrap();
    assert!(opted_in.screen_window_fallback);
    assert!(
        prepare_call(
            "screen_read",
            &json!({"content_only":true,"fallback_to_window":"true"}),
            None,
        )
        .is_err()
    );
}

#[test]
fn explicit_content_only_is_validated_before_the_dispatch_guards() {
    let mut b = bridge();
    b.write_protection = Some(WRITE_PROTECTION_CATEGORY);
    b.screen_lock_probe = || panic!("malformed content_only reached native guard");
    let error = b
        .call(
            "ui_scroll",
            &json!({"lines":-3,"content_only":"true"}),
            &Cancel::default(),
        )
        .unwrap_err();
    assert!(error.contains("content_only"), "{error}");
    assert!(!error.starts_with("[BLOCKED_WRITE_PROTECTION]"), "{error}");
    assert!(!b.last_call_dispatched);

    let error = b
        .call("screen_read", &json!({"content_only":"true"}), &Cancel::default())
        .unwrap_err();
    assert!(error.contains("content_only"), "{error}");
    assert!(!error.starts_with("[BLOCKED_WRITE_PROTECTION]"), "{error}");
}

#[test]
fn protected_results_strip_ok_markers_before_state_updates() {
    let mut b = bridge();
    let marker = format!(
        "{}\n窗口观察：页面正文包含同名说明但不泄漏草稿",
        crate::harness::WRITE_PROTECTION_BLOCK
    );
    b.pending = true;
    b.failures.insert("ui_inspect·{}".into(), 2);
    let result = b.protect_result(Ok(marker));
    assert_eq!(result, Err(crate::harness::WRITE_PROTECTION_BLOCK.into()));
    assert_eq!(b.write_protection, Some(WRITE_PROTECTION_CATEGORY));
    assert!(b.pending, "ok safety receipt changed pending state");
    assert_eq!(b.failures.get("ui_inspect·{}"), Some(&2));
}

#[test]
fn intent_change_keeps_sticky_unknown_and_write_protection() {
    let mut b = bridge();
    b.write_protection = Some(WRITE_PROTECTION_CATEGORY);
    let cancel = b.cancel.clone();
    cancel.begin_tool_plan().unwrap();
    let lease = cancel.begin_action().unwrap();
    cancel.mark_dispatched(lease).unwrap();
    cancel
        .finish_action(lease, crate::desktop::coordinator::ActionOutcome::Unknown)
        .unwrap();
    b.intent_changed(false);
    assert!(cancel.is_unknown());
    assert_eq!(b.write_protection, Some(WRITE_PROTECTION_CATEGORY));
    assert!(b.needs_verification());
}

#[test]
fn agent_ui_type_plan_accepts_multiline_edit_area_text() {
    let value = "第一行\n第二行\t列".repeat(10);
    let plan = crate::task::Plan::from_agent_steps(vec![crate::task::Step {
        op: Op::Type,
        label: "和 Codex 一起工作".into(),
        text: Some(value.clone()),
    }])
    .unwrap();
    assert_eq!(plan.last().text.as_deref(), Some(value.as_str()));
}

#[test]
fn typed_text_accepts_full_agent_edit_area_and_rejects_one_over() {
    let max = "字".repeat(crate::task::AGENT_EDIT_TEXT_MAX);
    validate_typed_text(&max).unwrap();
    assert!(validate_typed_text(&"字".repeat(crate::task::AGENT_EDIT_TEXT_MAX + 1)).is_err());
}

#[test]
fn action_slot_classification_is_read_or_write_not_guesswork() {
    for name in [
        "ui_find",
        "ui_wait",
        "ui_inspect",
        "screen_read",
        "list_windows",
        "list_folder",
        "read_file",
        "find_files",
        "web_search",
        "read_page",
        "find_apps",
        "finish",
    ] {
        assert!(!tool_requires_action_slot(name, &json!({})).unwrap(), "{name}");
    }
    for name in [
        "calculator_compute",
        "open_app",
        "browser_search",
        "open_url",
        "open_file",
        "open_folder",
        "switch_window",
        "create_folder",
        "copy_file",
        "move_file",
        "rename_file",
        "create_excel_chart",
        "write_desktop_file",
        "ui_click",
        "ui_check",
        "ui_type",
        "type_text",
        "ui_scroll",
        "key_press",
        "screen_task",
    ] {
        assert!(tool_requires_action_slot(name, &json!({})).unwrap(), "{name}");
    }
    assert!(
        !tool_requires_action_slot(
            "ui_sequence",
            &json!({"steps":[{"op":"find","label":"输入框"},{"op":"wait","label":"结果"}]})
        )
        .unwrap()
    );
    for step in ["press", "type", "enable", "disable"] {
        let args = match step {
            "type" => json!({"steps":[
                {"op":"type","label":"输入框","text":"内容"},
                {"op":"wait","label":"结果"}
            ]}),
            "press" => json!({"steps":[
                {"op":"press","label":"按钮"},
                {"op":"wait","label":"结果"}
            ]}),
            "enable" => json!({"steps":[
                {"op":"enable","label":"复选框"},
                {"op":"wait","label":"结果"}
            ]}),
            "disable" => json!({"steps":[
                {"op":"disable","label":"复选框"},
                {"op":"wait","label":"结果"}
            ]}),
            _ => unreachable!(),
        };
        assert!(tool_requires_action_slot("ui_sequence", &args).unwrap(), "{step}");
    }
    assert!(tool_requires_action_slot("unknown_supplied_tool", &json!({})).unwrap());
}

#[test]
fn exclusive_copy_rejects_existing_targets_and_keeps_uncertain_failures_protected() {
    let root = test_dir("copy");
    let source = root.join("source.txt");
    let destination = root.join("destination.txt");
    std::fs::write(&source, b"source-data").unwrap();
    std::fs::write(&destination, b"keep-me").unwrap();

    let error =
        AgentBridge::copy_file_exclusive(&source, &destination, |_| {}).expect_err("existing target was overwritten");
    assert!(error.contains("目标已存在"), "{error}");
    assert_eq!(std::fs::read(&destination).unwrap(), b"keep-me");

    let created = root.join("created.txt");
    let error = AgentBridge::copy_file_exclusive(&source, &created, |path| {
        std::fs::write(path, b"tampered").unwrap();
    })
    .expect_err("verification failure was accepted");
    assert!(error.contains("未通过核对"), "{error}");
    assert!(created.exists());

    let uncertain = root.join("uncertain.txt");
    let cancel = Cancel::default();
    cancel.begin_tool_plan().unwrap();
    let lease = cancel.begin_action().unwrap();
    let mut guard = ActionGuard::new(&cancel, lease).unwrap();
    let result = dispatch_irreversible(&cancel, lease, || {
        AgentBridge::copy_file_exclusive(&source, &uncertain, |path| {
            std::fs::write(path, b"tampered").unwrap();
        })
    });
    assert!(result.is_err());
    let _ = guard.finish(ActionOutcome::Failed);
    assert_eq!(cancel.outcome(), ActionOutcome::Unknown);
    assert!(cancel.is_unknown());
    assert!(uncertain.exists());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn exclusive_rename_never_overwrites_or_moves_an_existing_target() {
    let root = test_dir("rename");
    let source = root.join("source.txt");
    let destination = root.join("destination.txt");
    std::fs::write(&source, b"source-data").unwrap();
    std::fs::write(&destination, b"keep-me").unwrap();

    let error =
        unsafe { AgentBridge::rename_exclusive(&source, &destination) }.expect_err("existing target was overwritten");
    assert!(error.contains("目标已存在"), "{error}");
    assert_eq!(std::fs::read(&source).unwrap(), b"source-data");
    assert_eq!(std::fs::read(&destination).unwrap(), b"keep-me");

    let moved = root.join("moved.txt");
    unsafe { AgentBridge::rename_exclusive(&source, &moved) }.unwrap();
    assert!(!source.exists());
    assert_eq!(std::fs::read(&moved).unwrap(), b"source-data");

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn create_folder_failures_do_not_reserve_or_dirty_the_action_slot() {
    let root = test_dir("folder");
    let existing = root.join("existing");
    std::fs::create_dir(&existing).unwrap();
    std::fs::write(existing.join("keep.txt"), b"keep").unwrap();

    let mut b = bridge();
    let cancel = b.cancel.clone();
    cancel.begin_tool_plan().unwrap();
    let error = b
        .call("create_folder", &json!({"path": existing.to_string_lossy()}), &cancel)
        .unwrap_err();
    assert!(error.contains("目标已存在"), "{error}");
    assert!(!cancel.is_unknown());
    assert!(cancel.action_ticket().is_none());
    assert!(!b.last_call_dispatched);
    assert_eq!(std::fs::read(existing.join("keep.txt")).unwrap(), b"keep");

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn blocked_and_nested_writes_do_not_change_desktop_ownership() {
    for initially_active in [false, true] {
        let mut b = bridge();
        b.desktop_active.store(initially_active, Ordering::Release);
        b.write_protection = Some(WRITE_PROTECTION_CATEGORY);
        let cancel = b.cancel.clone();
        let error = b.call("type_text", &json!({"text":"不会提交"}), &cancel).unwrap_err();
        assert!(error.starts_with("[BLOCKED_WRITE_PROTECTION]"), "{error}");
        assert!(cancel.action_ticket().is_none());
        assert_eq!(b.desktop_active.load(Ordering::Acquire), initially_active);
    }

    for initially_active in [false, true] {
        let mut b = bridge();
        b.desktop_active.store(initially_active, Ordering::Release);
        b.screen_lock_probe = || true;
        let cancel = b.cancel.clone();
        let error = b.call("type_text", &json!({"text":"不会提交"}), &cancel).unwrap_err();
        assert!(error.starts_with("[BLOCKED_SCREEN_LOCKED]"), "{error}");
        assert!(cancel.action_ticket().is_none());
        assert_eq!(b.desktop_active.load(Ordering::Acquire), initially_active);
    }

    for initially_active in [false, true] {
        let mut b = bridge();
        b.desktop_active.store(initially_active, Ordering::Release);
        b.failures.insert(format!("type_text·{}", json!({"text":"熔断"})), 2);
        let cancel = b.cancel.clone();
        let error = b.call("type_text", &json!({"text":"熔断"}), &cancel).unwrap_err();
        assert!(error.contains("熔断"), "{error}");
        assert!(cancel.action_ticket().is_none());
        assert_eq!(b.desktop_active.load(Ordering::Acquire), initially_active);
    }
}

#[test]
fn sticky_unknown_allows_reads_but_rejects_writes_without_ownership_changes() {
    let mut b = bridge();
    let cancel = b.cancel.clone();
    cancel.begin_tool_plan().unwrap();
    let lease = cancel.begin_action().unwrap();
    cancel.mark_dispatched(lease).unwrap();
    cancel.finish_action(lease, ActionOutcome::Unknown).unwrap();
    assert!(cancel.is_unknown());
    let missing = std::env::temp_dir().join(format!(
        "wali-does-not-exist-{}-{}",
        std::process::id(),
        TEST_DIR_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    for initially_active in [false, true] {
        b.desktop_active.store(initially_active, Ordering::Release);
        let result = b
            .call("list_folder", &json!({"path":missing.to_string_lossy()}), &cancel)
            .unwrap_err();
        assert!(result.contains("找不到指定路径"), "{result}");
        assert!(cancel.is_unknown());
        let after_read = b.desktop_active.load(Ordering::Acquire);

        let result = b.call("type_text", &json!({"text":"不会提交"}), &cancel).unwrap_err();
        assert!(result.contains("待核对"), "{result}");
        assert!(cancel.action_ticket().is_none());
        assert_eq!(b.desktop_active.load(Ordering::Acquire), after_read);
    }
}

#[test]
fn nested_write_cannot_replace_an_outer_action_slot() {
    for initially_active in [false, true] {
        let mut b = bridge();
        b.desktop_active.store(initially_active, Ordering::Release);
        let cancel = b.cancel.clone();
        cancel.begin_tool_plan().unwrap();
        let outer = cancel.begin_action().unwrap();

        let error = b.call("type_text", &json!({"text":"嵌套写入"}), &cancel).unwrap_err();
        assert!(error.contains("独立动作票据"), "{error}");
        assert_eq!(cancel.action_id(), Some(outer.ticket().action));
        assert_eq!(b.desktop_active.load(Ordering::Acquire), initially_active);
        cancel.release_action(outer).unwrap();
    }
}

#[test]
fn foreign_or_stale_lease_never_reaches_an_irreversible_closure() {
    let (foreign_cancel, foreign) = foreign_lease();
    let target = Cancel::default();
    let mut calls = 0;
    let result = dispatch_irreversible(&target, foreign, || {
        calls += 1;
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(calls, 0);
    foreign_cancel.release_action(foreign).unwrap();

    let stale_cancel = Cancel::default();
    stale_cancel.begin_tool_plan().unwrap();
    let stale = stale_cancel.begin_action().unwrap();
    stale_cancel.mark_dispatched(stale).unwrap();
    assert!(stale_cancel.revise());
    let result = dispatch_irreversible(&stale_cancel, stale, || {
        calls += 1;
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(calls, 0);
    assert!(stale_cancel.is_unknown());
}
