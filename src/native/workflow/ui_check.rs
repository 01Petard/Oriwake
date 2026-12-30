// [INPUT]: 测试窗口与原生事件队列。
// [OUTPUT]: 验证模型工具桥和界面回执。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// Offline integration test. Exercise the actual tool bridge and AppKit event
// path with no model, capture, document edits or outgoing content.
fn check_focus_observation(bridge: &mut AgentBridge, url: &str, cancel: &Cancel) {
    use crate::harness::Tools;
    use serde_json::json;
    let url = reqwest::Url::parse(url).unwrap();
    assert!(crate::services::connection::local(&url));
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(2))
        .build()
        .unwrap();
    let focus = |step: u8| {
        let mut trigger = url.clone();
        trigger.set_path("/focus");
        trigger.set_query(Some(&format!("step={step}")));
        let start = Instant::now();
        loop {
            let ready = crate::services::model::block_on(async {
                client.get(trigger.clone()).send().await.unwrap().status().is_success()
            });
            if ready {
                break;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(3),
                "fixture focus did not settle"
            );
            std::thread::sleep(std::time::Duration::from_millis(35));
        }
    };
    focus(1);
    let scope = cancel.scoped();
    bridge.call("ui_inspect", &json!({}), &scope).unwrap();
    bridge.before_model(&scope);
    assert!(
        bridge.model_observation.is_some(),
        "Chrome observation or AX notifications unavailable",
    );
    let permit = bridge.model_observation.clone().unwrap();
    assert!(
        permit.invalidated_by().is_none(),
        "initial model observation is already stale"
    );

    let started = Instant::now();
    focus(2);
    let wait = Instant::now();
    let change = loop {
        if let Some(change) = permit.invalidated_by() {
            break change;
        }
        assert!(
            wait.elapsed() < std::time::Duration::from_secs(2),
            "AX focus change not delivered"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert_eq!(change.reason, "focus_changed");
    assert!(
        !bridge
            .view
            .as_ref()
            .unwrap()
            .still_current(bridge.pid, true, &scope)
            .unwrap()
    );
    focus(3);
    let wait = Instant::now();
    while !bridge
        .view
        .as_ref()
        .unwrap()
        .still_current(bridge.pid, true, &scope)
        .unwrap()
    {
        assert!(
            wait.elapsed() < std::time::Duration::from_secs(2),
            "original AX focus did not return"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    bridge.after_model();
    // A new model request without a new observation cannot re-arm the
    // snapshot, even though the original AX identity is current again.
    bridge.before_model(&scope);
    assert!(bridge.model_observation.as_ref().unwrap().invalidated_by().is_some());
    bridge.after_model();
    let checkpoint = cancel.dispatch_checkpoint();
    let key = json!({"key":"tab"});
    assert!(
        bridge
            .call("key_press", &key, &scope)
            .unwrap_err()
            .starts_with(crate::desktop::coordinator::STALE_OBSERVATION)
    );
    assert_eq!(cancel.dispatch_checkpoint(), checkpoint);
    println!(
        "Chrome AX focus round trip: old Tab rejected, native dispatches=0, change received {} ms after fixture trigger",
        change.at.saturating_duration_since(started).as_millis(),
    );

    bridge.call("ui_inspect", &json!({}), &scope).unwrap();
    bridge.before_model(&scope);
    assert!(bridge.model_observation.is_some());
    bridge.after_model();
    bridge.call("key_press", &key, &scope).unwrap();
    assert_eq!(cancel.dispatch_checkpoint(), checkpoint + 1);
    println!("Chrome stable fresh observation: exactly one Tab dispatched");
}

pub(in crate::native) unsafe fn check_ui_loop(a: &mut App, fixture: Option<String>, focus_check: bool) {
    use crate::harness::Tools;
    use serde_json::json;
    a.headless = true;
    a.demo.active = false;
    a.settings.speak_enabled = false;
    a.begin_job();
    let job = a.job.as_mut().unwrap();
    job.agent = true;
    let cancel = job.cancel.clone();
    let task_id = job.task_id;
    let desktop_active = job.desktop_active.clone();
    let id = a.session.revision;
    let tx = a.tx.clone();
    let profile = a.profile.clone();
    let screen = screen_frame().size;
    let excel_check = navigation::excel_delivery_check();
    let worker = std::thread::spawn(move || {
        let mut bridge = AgentBridge {
            usage: Default::default(),
            view: None,
            focus_watch: None,
            model_observation: None,
            open_presentation: false,
            has_model_turn: false,
            ever_action_ready: false,
            revision: 0,
            pending: false,
            desktop_active,
            tx,
            id,
            task_id,
            failures: std::collections::HashMap::new(),
            screen_tasks: 0,
            screen_reads: 0,
            scroll_after: None,
            last_screen: None,
            prefetch: None,
            stagnant_scroll: None,
            last_type_verified: false,
            last_call_dispatched: false,
            last_plan_verified: false,
            last_action_receipt: None,
            write_protection: None,
            progress: Arc::default(),
            resume_guard: false,
            approved: None,
            draft: None,
            risk_dialog: false,
            binding: None,
            needs_rebind: false,
            cancel: cancel.clone(),
            pid: 0,
            screen,
            screen_lock_probe: || unsafe { navigation::screen_locked() },
            profile,
        };
        if cli_args().get(1).is_some_and(|arg| arg == "--check-ppt-delivery") {
            std::fs::create_dir(navigation::test_dir()).unwrap();
            bridge.open_presentation =
                crate::desktop::navigation::opens_powerpoint_first("打开ppt，做个新的宣传java的技术的页面。");
            let receipt = bridge
                .call(
                    crate::documents::presentation::TOOL,
                    &json!({
                        "title":format!("Java 技术测试-{}", std::process::id()),
                        "slides":[{"title":"Java 技术","bullets":["跨平台运行","丰富的开源生态"]}]
                    }),
                    &cancel,
                )
                .unwrap();
            println!("{receipt}");
            assert!(!bridge.needs_verification() && receipt.contains("已在 Microsoft PowerPoint 打开"));
            return;
        }
        if let Some(url) = fixture {
            let ppt_check = cli_args().get(1).is_some_and(|arg| arg == "--check-browser-ppt");
            if focus_check || excel_check || ppt_check {
                assert!(reqwest::Url::parse(&url).is_ok_and(|url| crate::services::connection::local(&url)));
            }
            bridge.call("open_url", &json!({"url":&url}), &cancel).unwrap();
            if focus_check {
                return check_focus_observation(&mut bridge, &url, &cancel);
            }
            let expected = if excel_check {
                "WALI EXCEL 42"
            } else {
                "WALI FIXTURE ALPHA"
            };
            let read_args = json!({"content_only":true, "fallback_to_window":excel_check});
            let mut first = String::new();
            for _ in 0..8 {
                match bridge.call("screen_read", &read_args, &cancel) {
                    Ok(content)
                        if content.contains(expected)
                            && (excel_check || bridge.last_screen.as_ref().is_some_and(|read| read.ax_text)) =>
                    {
                        first = content;
                        break;
                    }
                    Ok(content) => println!(
                        "fixture OCR returned {} characters, marker absent: {}",
                        content.chars().count(),
                        content.chars().take(160).collect::<String>().replace('\n', " ")
                    ),
                    Err(error) => println!("fixture read failed: {error}"),
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            assert!(!first.is_empty(), "fixture marker missing from screen observation");
            if ppt_check {
                struct FixturePlanner;
                impl crate::harness::Brain for FixturePlanner {
                    fn turn(
                        &mut self,
                        messages: &[serde_json::Value],
                        tools: &serde_json::Value,
                    ) -> Result<crate::harness::Turn, String> {
                        assert_eq!(tools.as_array().unwrap().len(), 1);
                        assert_eq!(tools[0]["function"]["name"], crate::documents::presentation::TOOL);
                        let data: serde_json::Value =
                            serde_json::from_str(messages[1]["content"].as_str().unwrap()).unwrap();
                        let row = data["来源资料"]
                            .as_str()
                            .unwrap()
                            .lines()
                            .find(|line| line.contains("WALI FIXTURE ALPHA ROW 001"))
                            .unwrap();
                        crate::harness::parse_turn(&json!({"message":{"tool_calls":[{"function":{
                            "name":crate::documents::presentation::TOOL,
                            "arguments":{"title":format!("资料交接测试-{}",std::process::id()),
                                "slides":[{"title":"网页资料","bollets":[row]}]}
                        }}]}}))
                    }
                }
                std::fs::create_dir(navigation::test_dir()).unwrap();
                let mut session = crate::conversation::session::Session::default();
                session.remember(
                    "打开浏览器，搜索一下 WALI FIXTURE ALPHA。",
                    "[桌面任务] 计划：浏览器；结果：已向浏览器提交百度搜索",
                );
                let material = session.search_source().unwrap();
                assert!(material.body.is_empty());
                bridge.open_presentation = true;
                let output = crate::harness::run_acceptance_fixture(
                    &mut FixturePlanner,
                    &mut bridge,
                    "把这个搜索结果的内容整理到一份 PPT 里。",
                    None,
                    None,
                    Some(&material),
                    &cancel,
                    &mut || None,
                    &mut |_, _| {},
                )
                .unwrap();
                assert!(
                    output.outcome.is_success() && output.text.contains("已在 Microsoft PowerPoint 打开"),
                    "{}",
                    output.text
                );
                let path = navigation::test_dir().join(format!("资料交接测试-{}.pptx", std::process::id()));
                let deck = crate::documents::presentation::reopen(&path).unwrap();
                assert!(deck.bullets[0][0].contains("WALI FIXTURE ALPHA ROW 001"));
                println!("Browser to PowerPoint verified: {}", output.text);
                return;
            }
            if excel_check {
                let row = first
                    .lines()
                    .find(|line| line.contains(expected))
                    .expect("verified browser row missing");
                let dir = navigation::test_dir();
                std::fs::create_dir(&dir).unwrap();
                let receipt = bridge
                    .call(
                        crate::documents::workbook::TABLE_TOOL,
                        &json!({"title":"桌面交付验证", "headers":["网页内容","来源"], "rows":[[row, url]]}),
                        &cancel,
                    )
                    .unwrap();
                let file = dir.join("桌面交付验证.xlsx");
                assert!(receipt.contains(file.to_str().unwrap()));
                assert!(file.is_file() && !bridge.pending);
                println!("WALI_EXCEL_FILE {}", json!(file));
                return;
            }
            let repeat_start = Instant::now();
            let repeated = bridge
                .call("screen_read", &json!({"content_only":true}), &cancel)
                .unwrap();
            let fixture_rows = |s: &str| {
                s.lines()
                    .filter(|line| line.starts_with("WALI FIXTURE ALPHA ROW"))
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            };
            let rows = fixture_rows(&first);
            println!("fixture AX rows: {}", rows.len());
            assert!(
                !rows.is_empty() && rows == fixture_rows(&repeated),
                "visible fixture rows changed without scrolling"
            );
            println!(
                "screen read unchanged fixture: verified in {} ms",
                repeat_start.elapsed().as_millis()
            );
            // The fixture changes a visible marker while a synthetic model
            // wait is in progress. No desktop data is transferred by the
            // loopback request; it only advances the controlled test page.
            let mut advance = reqwest::Url::parse(&url).unwrap();
            if crate::services::connection::local(&advance) && first.contains("WALI LIVE ALPHA") {
                advance.set_path("/advance");
                crate::services::model::block_on(async move {
                    reqwest::Client::builder()
                        .no_proxy()
                        .timeout(std::time::Duration::from_secs(2))
                        .build()
                        .unwrap()
                        .get(advance)
                        .send()
                        .await
                        .unwrap()
                        .error_for_status()
                        .unwrap();
                });
                let uses_ax_text = bridge.last_screen.as_ref().is_some_and(|read| read.ax_text);
                bridge.before_model(&cancel.scoped());
                let start = Instant::now();
                if uses_ax_text {
                    assert!(bridge.prefetch.is_none(), "AX text does not need OCR prefetch");
                } else {
                    assert!(bridge.prefetch.is_some(), "viewport prefetch was not started");
                    while start.elapsed() < std::time::Duration::from_secs(2)
                        && bridge.prefetch.as_ref().is_some_and(|job| !job.finished())
                    {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                }
                bridge.after_model();
                let read_start = Instant::now();
                let mut updated = String::new();
                for _ in 0..6 {
                    updated = bridge
                        .call("screen_read", &json!({"content_only":true}), &cancel)
                        .unwrap();
                    if updated.contains("WALI LIVE BETA") {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
                assert!(updated.contains("WALI LIVE BETA"), "changed viewport marker missing");
                println!(
                    "model-wait prefetch: changed fixture verified in {} ms, model wait {} ms",
                    read_start.elapsed().as_millis(),
                    start.elapsed().as_millis()
                );
            }
            let snapshot_start = Instant::now();
            let sequence = video::current_frame().sequence;
            let snapshot = video::Reference::snapshot(video::current_capture(), &cancel).unwrap();
            assert!(
                snapshot.sequence() > sequence,
                "snapshot did not supply a new observation"
            );
            println!(
                "independent screenshot callback: {} ms",
                snapshot_start.elapsed().as_millis()
            );
            let start = Instant::now();
            let read = bridge
                .call("ui_scroll", &json!({"lines":-12,"read_content":true}), &cancel)
                .unwrap();
            let scrolled_rows = fixture_rows(&read);
            assert!(
                !scrolled_rows.is_empty() && rows != scrolled_rows,
                "scroll did not reveal new fixture rows"
            );
            assert!(!bridge.pending, "scroll remains pending after fresh text readback");
            println!(
                "screen read + scroll: fixture OCR changed; verified in {} ms",
                start.elapsed().as_millis()
            );
            let batch_start = Instant::now();
            let before_reads = bridge.screen_reads;
            let batch = bridge
                .call("ui_scroll", &json!({"lines":-6,"read_content":true,"pages":2}), &cancel)
                .unwrap();
            assert!(batch.contains("第 1 段") && batch.contains("第 2 段"));
            assert_eq!(bridge.screen_reads, before_reads + 2);
            assert!(!bridge.pending);
            println!(
                "two verified scroll reads in one tool call: {} ms",
                batch_start.elapsed().as_millis()
            );
            return;
        }
        let mut calculator_pid = 0;
        for name in ["Calculator", "Google Chrome"] {
            let opened = bridge.call("open_app", &json!({"name":name}), &cancel).unwrap();
            assert!(opened.contains("窗口观察"));
            let state = bridge.call("ui_inspect", &json!({}), &cancel).unwrap();
            let (_, data) = state.split_once("窗口观察：").unwrap();
            let parsed: serde_json::Value = serde_json::from_str(data).unwrap();
            let controls = parsed["控件"].as_array().unwrap().len();
            println!(
                "{name}: controls={controls}, focused role={}, modal={}",
                parsed["焦点类型"], parsed["弹窗"]
            );
            assert!(
                bridge
                    .view
                    .as_ref()
                    .unwrap()
                    .still_current(bridge.pid, true, &cancel)
                    .unwrap()
            );
            if name == "Calculator" {
                calculator_pid = bridge.pid;
                let content = bridge
                    .call("ui_inspect", &json!({"read_content":true}), &cancel)
                    .unwrap();
                let data = content.split("\n窗口观察：").next().unwrap().trim();
                let readout: serde_json::Value = serde_json::from_str(data).unwrap();
                let items = readout["文字"].as_array().unwrap();
                assert!(items.len() <= 48);
                assert!(readout["来源"].as_str().unwrap().contains("AX"));
                println!(
                    "Calculator: bounded static readout items={}, partial={}",
                    items.len(),
                    readout["部分列表"]
                );
            }
            if name == "Google Chrome" {
                assert_eq!(parsed["弹窗"], false);
                let chrome_pid = bridge.pid;
                let checkpoint = cancel.dispatch_checkpoint();
                let raw = bridge.call("list_running_apps", &json!({}), &cancel).unwrap();
                let apps: serde_json::Value = serde_json::from_str(&raw).unwrap();
                assert_eq!(apps["running"][0]["frontmost"], true);
                assert_eq!(cancel.dispatch_checkpoint(), checkpoint);
                for (target, expected) in [("Calculator", calculator_pid), ("Google Chrome", chrome_pid)] {
                    println!("Verifying foreground switch to {target}");
                    let receipt = bridge
                        .call("open_app", &json!({"name":target,"running_only":true}), &cancel)
                        .unwrap();
                    assert!(receipt.contains("已切换到") && receipt.contains("窗口观察"));
                    assert_eq!(bridge.pid, expected);
                    assert!(
                        bridge
                            .view
                            .as_ref()
                            .unwrap()
                            .still_current(expected, true, &cancel)
                            .unwrap()
                    );
                }
                println!("Running app discovery and Chrome → Calculator → Chrome verified against original processes");
                let response = bridge.call("key_press", &json!({"key":"cmd+l"}), &cancel).unwrap();
                assert!(response.contains("窗口观察"));
                let state = bridge.call("ui_inspect", &json!({}), &cancel).unwrap();
                let data: serde_json::Value = serde_json::from_str(state.split_once("窗口观察：").unwrap().1).unwrap();
                assert!(
                    matches!(
                        data["焦点类型"].as_str(),
                        Some("AXTextField" | "AXComboBox" | "AXSearchField")
                    ),
                    "unexpected role {}",
                    data["焦点类型"]
                );
                println!("Chrome: Cmd+L delivered to pinned process and address field focus verified");
            }
        }
    });
    let start = Instant::now();
    while !worker.is_finished() && start.elapsed().as_secs() < 40 {
        let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.01f64];
        let _: () = msg_send![run,runUntilDate:until];
        a.tick();
    }
    assert!(worker.is_finished(), "UI integration check timed out");
    worker.join().unwrap();
}
