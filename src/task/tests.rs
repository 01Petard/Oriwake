// [INPUT]: mod.rs的公开与内部接口。
// [OUTPUT]: 验证取消、动作租约和 Desktop 协议。
// [POS]: 仅在测试构建中编译，由 task/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
#[test]
fn direct_launch_preserves_browser_and_leaves_compound_goals_intact() {
    for (goal, browser) in [
        ("打开百度", "默认浏览器"),
        ("打开浏览器打开百度", "默认浏览器"),
        ("打开 Edge 打开百度", "Microsoft Edge"),
    ] {
        let plan = Plan::direct_launch(goal).unwrap();
        assert_eq!(plan.last().op, Op::Baidu);
        assert_eq!(plan.last().label, browser);
    }
    assert_eq!(Plan::direct_launch("打开 IDEA").unwrap().single_open(), Some("IDEA"));
    assert_eq!(
        Plan::direct_launch("打开 https://example.com/").unwrap().last().op,
        Op::Web
    );
    for goal in [
        "打开百度搜索天气",
        "打开浏览器，打开哔哩哔哩，随便播放一个视频",
        "打开 https://example.com/，然后下载图片",
        "打开终端，输入 ls",
    ] {
        assert!(Plan::direct_launch(goal).is_none(), "{goal}");
    }
}
#[test]
fn correction_retires_old_scopes_without_cancelling_task() {
    let task = Cancel::default();
    let old = task.scoped();
    let nested = old.scoped();
    old.begin_tool_plan().unwrap();
    old.change(0, IN_FLIGHT).unwrap();
    task.revise();
    assert!(old.superseded() && nested.superseded());
    assert_eq!(old.check().unwrap_err(), "意图已更新");
    assert!(old.change(IN_FLIGHT, 1).is_err());
    task.check().unwrap();
    let next = task.scoped();
    next.begin_tool_plan().unwrap();
    next.change(0, IN_FLIGHT).unwrap();
    task.stop();
    assert_eq!(next.check().unwrap_err(), "已取消");
    assert!(task.scoped().check().is_err());
}
#[test]
fn completion_and_correction_have_one_winner() {
    let cancelled = Cancel::default();
    let old = cancelled.scoped();
    assert!(cancelled.revise());
    assert!(!old.try_finish());
    assert!(cancelled.scoped().try_finish());
    assert!(!cancelled.revise());
    let completed = Cancel::default();
    assert!(completed.scoped().try_finish());
    assert!(!completed.revise());
}
#[test]
fn guarded_sequences_reject_unguarded_or_out_of_scope_actions() {
    use serde_json::json;
    for value in [
        json!([{"op":"press","label":"A"},{"op":"press","label":"B"},{"op":"wait","label":"done"}]),
        json!([{"op":"open","label":"Safari"},{"op":"wait","label":"done"}]),
        json!([{"op":"wait","label":"done"},{"op":"press","label":"A"}]),
        json!([{"op":"press","label":"A","script":"bad"},{"op":"wait","label":"done"}]),
    ] {
        assert!(Plan::guarded_steps(value).is_err());
    }
    let steps = Plan::guarded_steps(json!([{"op":"press","label":"A"},{"op":"wait","label":"done"}])).unwrap();
    assert_eq!(steps.len(), 2);
}
#[test]
fn guarded_sequence_stops_at_failed_postcondition_without_replaying() {
    use serde_json::json;
    struct Window {
        clicks: Vec<String>,
    }
    impl Desktop for Window {
        type Target = ();
        fn find(&mut self, step: &Step, _: &Cancel) -> Result<Option<((), Bounds)>, String> {
            if step.label == "required" {
                return Err("postcondition absent".into());
            }
            Ok(Some(((), Bounds(0., 0., 10., 10.))))
        }
        fn checked(&self, _: &()) -> Option<bool> {
            None
        }
        fn press(&mut self, step: &Step, _: (), cancel: &Cancel, _lease: ActionLease) -> Result<(), String> {
            cancel.check()?;
            self.clicks.push(step.label.clone());
            Ok(())
        }
    }
    let steps = Plan::guarded_steps(json!([
        {"op":"press","label":"first"},{"op":"wait","label":"required"},
        {"op":"press","label":"second"},{"op":"wait","label":"done"}]))
    .unwrap();
    let mut window = Window { clicks: Vec::new() };
    let outcome = run(
        &mut window,
        Plan::from_steps(steps).unwrap(),
        &Cancel::default(),
        |notice| {
            if let Notice::Confirm(_, _, tx, _) = notice {
                tx.send(()).unwrap();
            }
        },
    );
    assert!(outcome.is_err());
    assert_eq!(window.clicks, ["first"]);
}
#[derive(Default)]
struct Fake {
    checked: Option<bool>,
    calls: usize,
    presses: usize,
    fills: Vec<String>,
    fill_unverified: bool,
    appears_after: usize,
    changed: bool,
    trace: Vec<String>,
}
impl Desktop for Fake {
    type Target = Option<bool>;
    fn baidu(&mut self, browser: &str, query: &str, c: &Cancel, _lease: ActionLease) -> Result<(), String> {
        c.check()?;
        self.trace.push(browser.into());
        self.trace.push(query.into());
        Ok(())
    }
    fn switch(&mut self, name: &str, launch: bool, c: &Cancel, _lease: ActionLease) -> Result<(), String> {
        c.check()?;
        if name == "不存在" {
            return Err("missing".into());
        }
        self.trace
            .push(if launch { format!("open {name}") } else { name.into() });
        Ok(())
    }
    fn mark(&mut self, label: &str, c: &Cancel) -> Result<Bounds, String> {
        c.check()?;
        self.trace.push(label.into());
        Ok(Bounds(0., 0., 1., 1.))
    }
    fn find(&mut self, _: &Step, _: &Cancel) -> Result<Option<(Self::Target, Bounds)>, String> {
        self.calls += 1;
        Ok((self.calls > self.appears_after).then_some((self.checked, Bounds(0., 0., 30., 20.))))
    }
    fn checked(&self, t: &Self::Target) -> Option<bool> {
        *t
    }
    fn press(&mut self, step: &Step, _: Self::Target, cancel: &Cancel, _lease: ActionLease) -> Result<(), String> {
        cancel.check()?;
        if self.changed {
            return Err("changed".into());
        }
        self.presses += 1;
        self.checked = step.wanted();
        Ok(())
    }
    fn fill(
        &mut self,
        _: &Step,
        text: &str,
        _: Self::Target,
        cancel: &Cancel,
        lease: ActionLease,
    ) -> Result<(), String> {
        cancel.check()?;
        self.fills.push(text.into());
        cancel.mark_dispatched(lease)?;
        if self.fill_unverified {
            return Err("读回失败".into());
        }
        Ok(())
    }
}
fn plan(s: &str) -> Plan {
    Plan::local(s).unwrap()
}
#[test]
fn scroll_parses_lines_and_direction() {
    assert_eq!(plan("向下滚动 5 行").summary(), "滚动 -5 行");
    assert_eq!(plan("向上滚动 3 行").summary(), "滚动 3 行");
    assert_eq!(plan("滚动 2 行").summary(), "滚动 -2 行");
    let p = plan("切换到 Chrome，向下滚动 5 行");
    assert_eq!(p.0[1].describe(), "滚动 -5 行");
    assert!(Plan::local("向下滚动 0 行").is_err());
    assert!(Plan::local("向下滚动 13 行").is_err());
}
#[test]
fn compound_search_then_desktop_digest() {
    let p = plan("打开电脑浏览器，搜索一下今天的天气之后呢，把内容整理以后放到我的电脑桌面");
    assert_eq!(
        p.summary(),
        "打开「默认浏览器」 → 用「默认浏览器」在百度搜索「今天的天气」 → 整理搜索结果并保存到桌面「今天的天气整理」"
    );
    assert_eq!(p.last_search_query().as_deref(), Some("今天的天气"));
    assert_eq!(p.digest_query().as_deref(), Some("今天的天气"));
    let lead = p.before_digest().unwrap();
    assert_eq!(
        lead.summary(),
        "打开「默认浏览器」 → 用「默认浏览器」在百度搜索「今天的天气」"
    );
    let m = Plan::parse_for(
        r#"[{"op":"open","label":"默认浏览器"},{"op":"baidu","label":"默认浏览器","text":"今天的天气"},{"op":"digest","label":"今天的天气整理","text":"今天的天气"}]"#,
        "打开浏览器，搜索今天的天气，把内容整理放到桌面",
    )
    .unwrap();
    assert_eq!(m.summary(), p.summary());
    assert!(
        Plan::parse_for(
            r#"[{"op":"digest","label":"x"},{"op":"open","label":"浏览器"}]"#,
            "整理到桌面"
        )
        .is_err()
    );
}
#[test]
fn colloquial_browser_search_parses_locally() {
    let p = plan("你好，打开一下我的浏览器，搜索一下小富歌技术博客");
    assert_eq!(p.summary(), "用「默认浏览器」在百度搜索「小富歌技术博客」");
    assert!(p.starts_with_switch() && !p.requires_ax());
}
fn approve(n: Notice) {
    if let Notice::Confirm(_, _, tx, _) = n {
        tx.send(()).unwrap();
    }
}
#[test]
fn independent_find_then_click() {
    let mut desktop = Fake::default();
    let cancel = Cancel::default();
    for cmd in ["定位 保存", "点击 保存"] {
        cancel.begin_tool_plan().unwrap();
        run(&mut desktop, plan(cmd), &cancel, approve).unwrap();
    }
    assert_eq!(desktop.presses, 1);
}
#[test]
fn no_side_effect_for_read() {
    let mut d = Fake::default();
    run(
        &mut d,
        plan("定位 保存，然后等待 预览"),
        &Cancel::default(),
        |n| assert!(!matches!(n, Notice::Confirm(..))),
    )
    .unwrap();
    assert_eq!(d.presses, 0)
}
#[test]
fn invalid_plans_fail_closed() {
    for raw in [
        r#"[]"#,
        r#"[{"op":"shell","label":"x"}]"#,
        r#"[{"op":"press","label":"x","auto":true}]"#,
        r#"[{"op":"press","label":"  "}]"#,
        r#"[{"op":"press","label":"a\nb"}]"#,
        "点击 x",
    ] {
        assert!(Plan::parse_for(raw, "").is_err())
    }
    assert!(Plan::local(&"点击 A，".repeat(13)).is_err());
    assert!(Plan::local("点击 A，然后不要点击 B").is_err());
}
#[test]
fn default_browser_uses_local_action_and_keeps_user_text() {
    use crate::desktop::navigation::{Route, route};
    for phrase in [
        "打开我的浏览器",
        "打开浏览器",
        "请帮我打开一下我的默认浏览器。",
        "麻烦把我的浏览器打开吧",
        "启动系统默认浏览器",
        "打开网页浏览器",
        "打开一下我的电脑浏览器",
        "打开电脑上的浏览器",
        "打开电脑浏览器",
        "打开一下浏览器吧",
        "打开浏览器软件",
        "帮我打开我的电脑上的浏览器",
    ] {
        assert_eq!(route(phrase), Route::Sequence, "{phrase}");
        let p = plan(phrase);
        assert_eq!(p.summary(), "打开「默认浏览器」");
        let mut d = Fake::default();
        run(&mut d, p, &Cancel::default(), drop).unwrap();
        assert_eq!(d.trace, ["open 默认浏览器"]);
    }
    assert_eq!(plan("切换到我的浏览器").summary(), "切换到「默认浏览器」");
    assert_eq!(plan("打开我的世界").last().label, "我的世界");
    assert_eq!(plan("打开我的谷歌浏览器").last().label, "谷歌浏览器");
    assert_eq!(
        plan("打开我的浏览器，然后在搜索框输入我的浏览器")
            .last()
            .text
            .as_deref(),
        Some("我的浏览器")
    );
    let q = plan("打开我的浏览器，然后百度搜索 我的浏览器");
    assert_eq!(q.last().label, "默认浏览器");
    assert_eq!(q.last().text.as_deref(), Some("我的浏览器"));
    for q in [
        "不要打开我的浏览器",
        "怎么打开我的浏览器",
        "打开我的浏览器吗？",
        "你能打开浏览器吗",
    ] {
        assert_eq!(route(q), Route::Other);
    }
}
#[test]
fn generated_plan_only_changes_app_once_and_then_verifies() {
    let request = "调出我平常用的浏览器找到下载";
    let p = Plan::parse_for(
        r#"[{"op":"open","label":"浏览器"},{"op":"find","label":"下载"}]"#,
        request,
    )
    .unwrap();
    let mut d = Fake::default();
    run(&mut d, p, &Cancel::default(), drop).unwrap();
    assert_eq!(d.trace, ["open 默认浏览器"]);
    assert_eq!(d.calls, 1);
    for raw in [
        r#"[{"op":"open","label":"Safari"}]"#,
        r#"[{"op":"open","label":"浏览器"},{"op":"switch","label":"浏览器"}]"#,
        r#"[{"op":"open","label":"https://example.org"}]"#,
    ] {
        assert!(Plan::parse_for(raw, request).is_err());
    }
    assert!(Plan::parse_for(r#"[{"op":"open","label":"浏览器"}]"#, "帮我调出谷歌浏览器").is_err());
}
#[test]
fn model_plans_can_type_and_search() {
    let request = "打开我的浏览器，搜索一下今天的新闻";
    let p = Plan::parse_for(
        r#"[{"op":"open","label":"默认浏览器"},{"op":"baidu","label":"默认浏览器","text":"今天的新闻"}]"#,
        request,
    )
    .unwrap();
    assert_eq!(
        p.summary(),
        "打开「默认浏览器」 → 用「默认浏览器」在百度搜索「今天的新闻」"
    );
    let mut d = Fake::default();
    run(&mut d, p, &Cancel::default(), drop).unwrap();
    assert_eq!(d.trace, ["open 默认浏览器", "默认浏览器", "今天的新闻"]);
    let t = Plan::parse_for(
        r#"[{"op":"open","label":"访达"},{"op":"type","label":"搜索","text":"报告"}]"#,
        "打开访达，在搜索输入报告",
    )
    .unwrap();
    assert!(t.last().op == Op::Type && t.last().text.as_deref() == Some("报告"));
    for raw in [
        r#"[{"op":"open","label":"默认浏览器"},{"op":"baidu","label":"默认浏览器"}]"#,
        r#"[{"op":"baidu","label":"默认浏览器","text":"x"},{"op":"find","label":"x"}]"#,
        r#"[{"op":"baidu","label":"文本编辑","text":"x"}]"#,
        r#"[{"op":"open","label":"访达"},{"op":"type","label":"搜索","text":"\u{202e}x"}]"#,
    ] {
        assert!(Plan::parse_for(raw, "打开我的浏览器搜索一下").is_err(), "{raw}");
    }
}
#[test]
fn vendor_expanded_app_names_stay_grounded() {
    let p = Plan::parse_for(
        r#"[{"op":"open","label":"Microsoft Excel"}]"#,
        "打开 excel 汇总成图表数据",
    )
    .unwrap();
    assert_eq!(p.opening(), Some("Microsoft Excel"));
    assert!(
        Plan::parse_for(
            r#"[{"op":"open","label":"Microsoft Word"}]"#,
            "打开 excel 汇总成图表数据"
        )
        .is_err(),
        "a different product is still ungrounded"
    );
}
#[test]
fn model_plan_can_hand_off_to_the_screen_agent() {
    let request = "打开我的浏览器，去京东看看手机壳的价格";
    let raw = r#"[{"op":"open","label":"默认浏览器"},{"op":"assist","label":"看屏操作","text":"打开我的浏览器，去京东看看手机壳的价格"}]"#;
    let p = Plan::parse_for(raw, request).unwrap();
    assert!(p.pilot() && p.starts_with_switch() && p.needs_video());
    let lead = p.before_assist().unwrap();
    assert_eq!(lead.summary(), "打开「默认浏览器」");
    assert_eq!(lead.0.len(), 1);
    assert!(Plan::parse_for(raw, "打开计算器").is_err(), "ungrounded app");
    for bad in [
        r#"[{"op":"assist","label":"看屏操作"}]"#,
        r#"[{"op":"assist","label":"看图操作","text":""}]"#,
        r#"[{"op":"assist","label":"自由操作","text":"x"}]"#,
        r#"[{"op":"assist","label":"看屏操作","text":"x"},{"op":"find","label":"x"}]"#,
    ] {
        assert!(Plan::parse_for(bad, request).is_err(), "{bad}");
    }
    assert!(plan("打开我的浏览器").before_assist().is_none());
}
#[test]
fn review_only_gates_plans_that_change_something() {
    let search = Plan::parse_for(
        r#"[{"op":"open","label":"默认浏览器"},{"op":"baidu","label":"默认浏览器","text":"今天的天气"}]"#,
        "打开电脑上的浏览器之后，随意搜一个内容就行",
    )
    .unwrap();
    assert!(!search.needs_review());
    assert!(!plan("打开我的浏览器，然后定位 下载").needs_review());
    assert!(
        Plan::parse_for(
            r#"[{"op":"open","label":"默认浏览器"},{"op":"press","label":"下载"}]"#,
            "打开我的浏览器并点下载"
        )
        .unwrap()
        .needs_review()
    );
    assert!(
        Plan::parse_for(
            r#"[{"op":"open","label":"访达"},{"op":"type","label":"搜索","text":"报告"}]"#,
            "打开访达在搜索输入报告"
        )
        .unwrap()
        .needs_review()
    );
    assert!(
        Plan::parse_for(
            r#"[{"op":"open","label":"默认浏览器"},{"op":"assist","label":"看屏操作","text":"去京东看看"}]"#,
            "打开我的浏览器去京东看看"
        )
        .unwrap()
        .needs_review()
    );
    assert!(
        Plan::parse_for(r#"[{"op":"assist","label":"看屏操作","text":"帮我看看"}]"#, "帮我看看")
            .unwrap()
            .needs_review()
    );
}
#[test]
fn launch_is_local_and_verified_before_follow_up() {
    let mut d = Fake::default();
    let p = plan("你好，请帮我打开瓦砾一片，然后定位 设置");
    assert_eq!(
        crate::desktop::navigation::app_query(&p.0[0].label).as_deref(),
        Some("waliapi")
    );
    assert!(p.starts_with_switch() && p.requires_desktop());
    run(&mut d, p, &Cancel::default(), drop).unwrap();
    assert_eq!(d.trace, ["open 瓦砾一片"]);
    assert_eq!(d.calls, 1);
    assert!(run(&mut d, plan("启动 不存在，然后定位 设置"), &Cancel::default(), drop).is_err());
    assert_eq!(d.calls, 1);
    assert!(Plan::parse_for(r#"[{"op":"open","label":"WaLiAPI"}]"#, "打开计算器").is_err());
    assert!(Plan::local("打开").is_err());
    assert!(Plan::local("打开 WaLiAPI，然后不要点击设置").is_err());
}
#[test]
fn model_and_local_agree() {
    let p = Plan::parse_for(
        r#"[{"op":"enable","label":"同步"},{"op":"find","label":"完成"}]"#,
        "勾选同步，找到完成",
    )
    .unwrap();
    assert_eq!(p.0, plan("勾选 同步，然后定位 完成").0)
}
#[test]
fn cancel_after_confirmation() {
    let mut d = Fake::default();
    let c = Cancel::default();
    let r = run(&mut d, plan("点击 A"), &c, |n| {
        if let Notice::Confirm(_, _, tx, _) = n {
            tx.send(()).unwrap();
            c.stop()
        }
    });
    assert!(r.is_err());
    assert_eq!(d.presses, 0)
}
#[test]
fn expired_even_if_queued() {
    let (tx, rx) = mpsc::channel();
    tx.send(()).unwrap();
    assert!(await_permission(rx, Instant::now(), &Cancel::default()).is_err())
}
#[test]
fn no_confirmation_no_click() {
    let mut d = Fake::default();
    assert!(run(&mut d, plan("点击 A"), &Cancel::default(), drop).is_err());
    assert_eq!(d.presses, 0)
}
#[test]
fn one_confirmation_one_click() {
    let mut d = Fake::default();
    let mut prompts = 0;
    let r = run(&mut d, plan("点击 A，然后点击 B"), &Cancel::default(), |n| {
        if let Notice::Confirm(_, _, tx, _) = n {
            prompts += 1;
            if prompts == 1 {
                tx.send(()).unwrap()
            }
        }
    });
    assert!(r.is_err());
    assert_eq!(d.presses, 1)
}
#[test]
fn skip_then_verify() {
    let mut d = Fake {
        checked: Some(true),
        ..Fake::default()
    };
    run(&mut d, plan("勾选 A，然后取消勾选 A"), &Cancel::default(), approve).unwrap();
    assert_eq!((d.presses, d.calls, d.checked), (1, 3, Some(false)))
}
#[test]
fn unknown_checkbox_lands_on_target_via_set() {
    // The desktop layer writes the wanted state idempotently (or refuses)
    // when the current state is unreadable — never a blind toggle. The
    // Fake's press already records the wanted state, so the plan verifies.
    let mut d = Fake::default();
    run(&mut d, plan("勾选 A"), &Cancel::default(), approve).unwrap();
    assert_eq!((d.presses, d.checked), (1, Some(true)));
    // Already at the target state: no second click.
    run(&mut d, plan("勾选 A"), &Cancel::default(), approve).unwrap();
    assert_eq!(d.presses, 1)
}
#[test]
fn changed_target_stops_plan() {
    let mut d = Fake {
        changed: true,
        ..Fake::default()
    };
    assert!(run(&mut d, plan("点击 A，然后点击 B"), &Cancel::default(), approve).is_err());
    assert_eq!((d.calls, d.presses), (1, 0))
}
#[test]
fn wait_until_visible() {
    let mut d = Fake {
        appears_after: 1,
        ..Fake::default()
    };
    run(&mut d, plan("等待 完成"), &Cancel::default(), approve).unwrap();
    assert_eq!((d.calls, d.presses), (2, 0))
}

mod wait;

#[test]
fn held_workers_cannot_dispatch_or_finish_after_correction_or_cancel() {
    for i in 0..20 {
        for stop in [false, true] {
            let task = Cancel::default();
            let old = task.scoped();
            old.begin_tool_plan().unwrap();
            let lease = old.begin_action().unwrap();
            task.set_routing(true);
            assert!(old.check_write().is_err());
            assert!(old.mark_dispatched(lease).is_err());
            assert!(!old.try_finish());
            let (tx, rx) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                old.wait_for_route();
                assert!(old.check_write().is_err());
                assert!(old.mark_dispatched(lease).is_err());
                assert!(!old.try_finish());
            });
            if stop {
                task.stop();
                assert!(!task.publish_revision(&tx, "迟到".into()));
                assert!(rx.try_recv().is_err());
            } else {
                assert!(task.publish_revision(&tx, format!("修订{i}")));
                assert!(task.publish_revision(&tx, "第二次改口".into()));
                assert_eq!(task.revision(), 3);
                assert_eq!(
                    rx.try_iter().collect::<Vec<_>>(),
                    [format!("修订{i}"), "第二次改口".into()]
                );
                task.set_routing(false);
            }
            worker.join().unwrap();
            assert!(!task.was_dispatched());
        }
    }
}

#[test]
fn closed_inbox_cannot_bump_revision() {
    let task = Cancel::default();
    let (tx, rx) = std::sync::mpsc::channel();
    drop(rx);
    assert!(!task.publish_revision(&tx, "不会送达".into()));
    assert_eq!(task.revision(), 1);
}
