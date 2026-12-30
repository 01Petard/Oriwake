// [INPUT]: 模拟等待探测结果。
// [OUTPUT]: 验证超时和目标可见性。
// [POS]: 仅在测试构建中编译，由 task/tests.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
struct WaitFake {
    probes: Vec<WaitProbe<Option<bool>>>,
    calls: usize,
    presses: usize,
}

impl Desktop for WaitFake {
    type Target = Option<bool>;
    fn find(&mut self, _: &Step, _: &Cancel) -> Result<Option<(Self::Target, Bounds)>, String> {
        panic!("wait_probe must be used directly instead of find plus a second check");
    }
    fn wait_probe(&mut self, _: &Step, _: &Cancel) -> Result<WaitProbe<Self::Target>, String> {
        self.calls += 1;
        if self.probes.is_empty() {
            Ok(WaitProbe::AbsentProvisional)
        } else {
            Ok(self.probes.remove(0))
        }
    }
    fn checked(&self, target: &Self::Target) -> Option<bool> {
        *target
    }
    fn press(&mut self, _: &Step, _: Self::Target, _: &Cancel, _lease: ActionLease) -> Result<(), String> {
        self.presses += 1;
        Ok(())
    }
}

#[test]
fn wait_probe_accepts_provisional_then_found_in_two_probes() {
    let mut desktop = WaitFake {
        probes: vec![
            WaitProbe::AbsentProvisional,
            WaitProbe::Found(None, Bounds(0., 0., 30., 20.)),
        ],
        calls: 0,
        presses: 0,
    };
    let step = Plan::local("等待 完成").unwrap().0.remove(0);
    let (_, frame) = observe(
        &mut desktop,
        &step,
        &Cancel::default(),
        Duration::from_millis(200),
        false,
    )
    .unwrap();
    assert_eq!(frame.0, 0.);
    assert_eq!((desktop.calls, desktop.presses), (2, 0));
}

#[test]
fn persistent_provisional_wait_is_not_reported_as_proven_absence() {
    let mut desktop = WaitFake {
        probes: vec![],
        calls: 0,
        presses: 0,
    };
    let step = Plan::local("等待 完成").unwrap().0.remove(0);
    let error = observe(
        &mut desktop,
        &step,
        &Cancel::default(),
        Duration::from_millis(20),
        false,
    )
    .err()
    .unwrap();
    assert!(error.starts_with("[BLOCKED_OBSERVATION_INCOMPLETE]"), "{error}");
    assert!(error.contains("观察不完整"), "{error}");
    assert!(error.contains("未把稀疏或未稳定观察当作目标不存在"), "{error}");
    assert!(!error.contains("已确认当前窗口稳定且没有该目标"), "{error}");
    assert!(desktop.calls >= 1);
}

#[test]
fn settled_absence_stops_immediately_without_another_probe() {
    let mut desktop = WaitFake {
        probes: vec![WaitProbe::AbsentSettled],
        calls: 0,
        presses: 0,
    };
    let step = Plan::local("等待 完成").unwrap().0.remove(0);
    let error = observe(&mut desktop, &step, &Cancel::default(), Duration::from_secs(2), false)
        .err()
        .unwrap();
    assert!(error.contains("已确认当前窗口稳定且没有该目标"), "{error}");
    assert_eq!((desktop.calls, desktop.presses), (1, 0));
}

#[test]
fn verify_failure_keeps_its_non_retrying_semantics() {
    let mut desktop = WaitFake {
        probes: vec![WaitProbe::Found(None, Bounds(0., 0., 30., 20.))],
        calls: 0,
        presses: 0,
    };
    let step = Plan::local("勾选 A").unwrap().0.remove(0);
    let error = observe(&mut desktop, &step, &Cancel::default(), Duration::ZERO, true)
        .err()
        .unwrap();
    assert_eq!(error, "未能核实变更，已停止，不会重复点击");
    assert_eq!((desktop.calls, desktop.presses), (1, 0));
}

#[test]
fn resume_skips_committed() {
    let c = Cancel::default();
    let mut d = Fake::default();
    let original = plan("点击 A，然后点击 B");
    let mut rest = None;
    let result = run(&mut d, original.clone(), &c, |n| match n {
        Notice::Confirm(_, _, tx, _) => tx.send(()).unwrap(),
        Notice::Progress(text) if text.contains("已提交按键") => rest = c.interrupt(&original).unwrap(),
        _ => {}
    });
    assert!(result.is_err());
    assert_eq!(d.presses, 1);
    assert_eq!(rest.unwrap().summary(), "点击「B」");
}
#[test]
fn ambiguous_commit_never_replays() {
    let c = Cancel::default();
    c.change(0, IN_FLIGHT).unwrap();
    assert!(c.interrupt(&plan("点击 A")).is_err());
    assert!(c.check().is_err());
    assert!(c.change(IN_FLIGHT, 1).is_err());
}
#[test]
fn sequential_tools_keep_stop_and_uncertain_actions() {
    let c = Cancel::default();
    c.change(0, 1).unwrap();
    c.begin_tool_plan().unwrap();
    c.change(0, IN_FLIGHT).unwrap();
    assert!(c.begin_tool_plan().is_err());
    c.change(IN_FLIGHT, 1).unwrap();
    c.stop();
    assert!(c.begin_tool_plan().is_err());
    assert!(c.check().is_err());
}
#[test]
fn stop_prevents_reservation() {
    let c = Cancel::default();
    let p = plan("等待 A");
    assert!(c.interrupt(&p).unwrap().is_some());
    assert!(c.change(0, IN_FLIGHT).is_err());
    assert!(c.interrupt(&p).is_err());
}

#[test]
fn verified_result_survives_finish_but_not_stop_or_correction() {
    let task = Cancel::default();
    let old = task.scoped();
    assert!(task.revise());
    assert!(!old.accepts_verified_result());

    let current = task.scoped();
    assert!(current.accepts_verified_result());
    assert!(current.try_finish());
    assert!(current.check().is_err());
    assert!(current.accepts_verified_result());

    task.stop();
    assert!(!current.accepts_verified_result());
}

#[test]
fn dispatch_report_is_sticky_and_scoped_to_the_same_operation() {
    let root = Cancel::default();
    let scope = root.scoped();
    assert!(!root.was_dispatched());
    assert!(!scope.was_dispatched());

    let lease = scope.begin_action().unwrap();
    scope.mark_dispatched(lease).unwrap();
    assert!(scope.was_dispatched());
    assert!(root.was_dispatched());

    // State transitions do not erase the fact that native dispatch crossed
    // its mutation boundary.
    scope.change(0, IN_FLIGHT).unwrap();
    scope.finish_action(lease, ActionOutcome::Succeeded).unwrap();
    scope.change(IN_FLIGHT, 1).unwrap();
    assert!(scope.was_dispatched());
    assert!(root.was_dispatched());

    scope.begin_tool_plan().unwrap();
    assert!(!scope.was_dispatched());
    assert!(!root.was_dispatched());

    let lease = root.begin_action().unwrap();
    root.mark_dispatched(lease).unwrap();
    root.finish_action(lease, ActionOutcome::Succeeded).unwrap();
    assert!(scope.was_dispatched());
    scope.begin_tool_plan().unwrap();
    assert!(!root.was_dispatched());

    // A failed new-plan reservation preserves the prior uncertain action
    // and does not clear the dispatch report.
    let lease = scope.begin_action().unwrap();
    scope.mark_dispatched(lease).unwrap();
    scope.change(0, IN_FLIGHT).unwrap();
    assert!(scope.begin_tool_plan().is_err());
    assert!(scope.was_dispatched());
    assert!(root.was_dispatched());
}

#[test]
fn across_apps() {
    let mut d = Fake::default();
    run(
        &mut d,
        plan("请切换到 A，然后圈出 订单乙右侧的查看，切换到 B，点击 完成"),
        &Cancel::default(),
        approve,
    )
    .unwrap();
    assert_eq!(d.trace, ["A", "订单乙右侧的查看", "B"]);
    assert_eq!(d.presses, 1);
}
#[test]
fn failed_switch_aborts() {
    let mut d = Fake::default();
    assert!(
        run(
            &mut d,
            plan("切换到 不存在，然后点击 完成"),
            &Cancel::default(),
            approve
        )
        .is_err()
    );
    assert_eq!((d.calls, d.presses), (0, 0));
}
#[test]
fn resume_after_switch() {
    let mut d = Fake::default();
    let c = Cancel::default();
    let p = plan("切换到 A，点击 保存，切换到 B");
    let mut rest = None;
    assert!(
        run(&mut d, p.clone(), &c, |n| {
            if matches!(n, Notice::Progress(text) if text.contains("已切换前台应用")) {
                rest = c.interrupt(&p).unwrap()
            }
        })
        .is_err()
    );
    run(&mut d, rest.unwrap(), &Cancel::default(), approve).unwrap();
    assert_eq!(d.trace, ["A", "B"]);
    assert_eq!(d.presses, 1);
}
#[test]
fn remote_plan_without_grounded_application_stays_in_window() {
    for op in ["switch", "mark", "type", "baidu"] {
        assert!(Plan::parse_for(&format!(r#"[{{"op":"{op}","label":"Safari"}}]"#), "查看下载").is_err())
    }
}

#[test]
fn spoken_chrome_and_baidu_dispatch_as_one_browser_request() {
    for (command, browser, query) in [
        ("打开谷歌浏览器使用百度搜索", "Google Chrome", ""),
        (
            "请打开 Chrome，然后用百度搜索 Rust & 操作电脑",
            "Google Chrome",
            "Rust & 操作电脑",
        ),
        ("打开Safari并在百度搜索猫", "Safari", "猫"),
        ("百度搜索 雨天", "浏览器", "雨天"),
    ] {
        assert_eq!(
            crate::desktop::navigation::route(command),
            crate::desktop::navigation::Route::Sequence
        );
        let plan = plan(command);
        assert!(plan.starts_with_switch() && plan.requires_desktop());
        let mut desktop = Fake::default();
        run(&mut desktop, plan, &Cancel::default(), |_| {}).unwrap();
        assert_eq!(desktop.trace, [browser, query]);
        assert_eq!(desktop.calls, 0);
    }
    let chrome = plan("打开谷歌浏览器");
    assert_eq!(chrome.last().op, Op::Open);
    assert_eq!(
        crate::desktop::navigation::app_query(&chrome.last().label).as_deref(),
        Some("com.google.chrome")
    );
}

#[test]
fn local_fill_keeps_text_literal() {
    for input in [
        "在 搜索框 输入 你好，然后打开访达；继续？",
        "打开 访达，然后定位 搜索框，然后输入 你好，然后打开访达；继续？",
    ] {
        assert_eq!(
            crate::desktop::navigation::route(input),
            crate::desktop::navigation::Route::Sequence
        );
        let plan = plan(input);
        assert_eq!(plan.last().op, Op::Type);
        assert_eq!(plan.last().label, "搜索框");
        assert_eq!(plan.last().text.as_deref(), Some("你好，然后打开访达；继续？"));
        assert!(plan.requires_desktop());
        assert!(plan.guide_label().is_none());
    }
    assert!(Plan::local("输入 你好").is_err());
    assert!(Plan::local("定位 搜索框，然后输入").is_err());
    assert!(Plan::local("在 搜索框 输入 第一行\n第二行").is_err());
    assert!(Plan::local("定位 搜索框，切换到 访达，输入 你好").is_err());
}

#[test]
fn agent_edit_area_allows_multiline_while_strict_plans_remain_single_line() {
    let multiline = "第一行\n第二行\t列";
    let step = |text: String| {
        vec![Step {
            op: Op::Type,
            label: "和 Codex 一起工作".into(),
            text: Some(text),
        }]
    };
    let plan = Plan::from_agent_steps(step(multiline.into())).unwrap();
    assert_eq!(plan.last().text.as_deref(), Some(multiline));
    Plan::from_agent_steps(step("字".repeat(AGENT_EDIT_TEXT_MAX))).unwrap();
    assert!(Plan::from_agent_steps(step(String::new())).is_err());
    assert!(Plan::from_agent_steps(step("字".repeat(AGENT_EDIT_TEXT_MAX + 1))).is_err());
    for bad in ["bad\u{0007}text", "a\u{202e}b", "a\u{2028}b", "a\u{2029}b"] {
        assert!(Plan::from_agent_steps(step(bad.into())).is_err());
    }
    assert!(Plan::from_steps(step(multiline.into())).is_err());
    assert!(Plan::from_steps(step("字".repeat(161))).is_err());
    let guarded = Plan::guarded_steps(serde_json::json!([
        {"op":"type","label":"搜索框","text":"第一行\n第二行"},
        {"op":"wait","label":"结果"}
    ]));
    assert!(guarded.is_err());
    assert!(Plan::local("在 搜索框 输入 第一行\n第二行").is_err());
}

#[test]
fn fill_requires_confirmation_and_a_verified_result() {
    let fill = plan("定位 搜索框，然后输入 中文，测试");
    let mut desktop = Fake::default();
    assert!(run(&mut desktop, fill.clone(), &Cancel::default(), |_| {}).is_err());
    assert!(desktop.fills.is_empty());
    let mut verified = false;
    let receipt = run(&mut desktop, fill.clone(), &Cancel::default(), |notice| match notice {
        Notice::Confirm(_, preview, tx, _) => {
            assert!(preview.contains("中文，测试"));
            tx.send(()).unwrap();
        }
        Notice::Verified(_) => verified = true,
        _ => {}
    })
    .unwrap();
    assert!(verified);
    assert!(receipt.contains("精确读回") && receipt.contains("无需再次 ui_inspect 或 screen_read"));
    let cancel = Cancel::default();
    desktop.fill_unverified = true;
    assert_eq!(
        run(&mut desktop, fill.clone(), &cancel, approve).unwrap_err(),
        "读回失败"
    );
    assert_eq!(desktop.fills, ["中文，测试", "中文，测试"]);
    assert_eq!(desktop.presses, 0);
    assert!(cancel.interrupt(&fill).is_err());
}

#[test]
fn pronoun_stays_in_current_app() {
    let p = plan("切换到 A，定位 订单乙右侧的查看，然后点击它");
    assert_eq!(p.last().label, "订单乙右侧的查看");
    assert!(Plan::local("定位 预览，切换到 B，点击它").is_err());
    assert!(Plan::local("圈出 预览，点击它").is_err());
}

#[test]
fn referenced_label_never_becomes_commands() {
    let name = "保存，然后切换到 Safari";
    let p = Plan::literal(Op::Press, name.into()).unwrap();
    assert!(!p.requires_desktop());
    assert_eq!(p.last().label, name);
    assert!(p.guide_label().is_none());
}
