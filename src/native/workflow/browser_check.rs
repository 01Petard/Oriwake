// [INPUT]: 回环网页和工作簿。
// [OUTPUT]: 验证浏览器来源、冲突与导出。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// ---- Browser source-tracking check -----------------------------------------
// Drives the real default browser against a loopback fixture: opens the
// search page, reads two sources in separate tabs, detects one conflicting
// fact, closes a tab and re-reads the remaining page, crosses a login wall,
// writes a sourced workbook, and proves the old capture is rejected after
// the page changes.

fn browser_read_body(out: &str) -> String {
    out.splitn(3, '\n').nth(2).unwrap_or("").trim().to_owned()
}

fn browser_read_until(bridge: &mut AgentBridge, marker: &str, label: &str) -> Result<String, String> {
    let cancel = bridge.cancel.clone();
    let scope = cancel.scoped();
    let mut last = String::new();
    for _ in 0..30 {
        bridge.screen_reads = 0;
        match bridge.call("screen_read", &json!({"content_only":true}), &scope) {
            Ok(out) => {
                let body = browser_read_body(&out);
                if body.contains(marker) && bridge.last_screen.as_ref().is_some_and(|read| read.ax_text) {
                    bridge.screen_reads = 0;
                    return Ok(body);
                }
                last = body;
            }
            Err(error) => last = format!("ERR {error}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(180));
    }
    Err(format!(
        "{label}: 未读到「{marker}」，最后内容：{}",
        last.chars().take(140).collect::<String>()
    ))
}

fn browser_capture(
    bridge: &AgentBridge,
    url: &str,
    title: &str,
    body: &str,
) -> Result<crate::services::browser_research::VerifiedPage, String> {
    let window_title = controls::observe::focused_window(bridge.pid)
        .map(|state| state.title)
        .unwrap_or_default();
    let ax_text = bridge.last_screen.as_ref().is_some_and(|read| read.ax_text);
    let capture = crate::services::browser_research::Capture {
        url: url.to_owned(),
        title: title.to_owned(),
        window_title,
        text: body.to_owned(),
        ax_text,
    };
    crate::services::browser_research::verify_capture(&capture)
}

pub(super) fn xlsx_contains(path: &std::path::Path, needles: &[&str]) -> Result<bool, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("无法读取工作簿：{e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("工作簿格式无效：{e}"))?;
    let mut all = String::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| format!("工作簿条目损坏：{e}"))?;
        if entry.name().ends_with(".xml") {
            use std::io::Read;
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .map_err(|e| format!("工作簿文字损坏：{e}"))?;
            all.push_str(&text);
        }
    }
    Ok(needles.iter().all(|needle| {
        let escaped = needle.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        all.contains(needle) || all.contains(&escaped)
    }))
}

pub(in crate::native) unsafe fn check_browser_sources(a: &mut App, base: Option<String>) {
    use crate::harness::Tools;
    use crate::services::browser_research as browse;
    use serde_json::json;
    let base = base.expect("需要本地测试站点地址");
    let origin = reqwest::Url::parse(&base).expect("测试站点地址无效");
    assert!(crate::services::connection::local(&origin), "需要回环测试站点");
    let root = base.trim_end_matches('/').to_owned();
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
        let scope = cancel.scoped();
        // Close fixture tabs left by an interrupted earlier run so repeated
        // acceptance runs neither leak tabs nor make switch ambiguous.
        let cleanup_tabs = |bridge: &mut AgentBridge| {
            for title in [
                "WALI 搜索索引",
                "WALI 来源甲",
                "WALI 来源乙",
                "WALI 登录",
                "WALI 会员资料",
            ] {
                for _ in 0..12 {
                    let listed = bridge
                        .call("browser_tabs", &json!({"action":"list"}), &scope)
                        .unwrap_or_default();
                    if !listed.lines().any(|line| line.trim_end().contains(title)) {
                        break;
                    }
                    if let Err(error) = bridge.call("browser_tabs", &json!({"action":"close","title":title}), &scope) {
                        println!("cleanup tab {title}: {error}");
                        break;
                    }
                }
            }
        };
        bridge
            .call("open_app", &json!({"name":"Google Chrome"}), &scope)
            .expect("激活 Chrome 失败");
        cleanup_tabs(&mut bridge);
        // 1. Search page.
        bridge
            .call("open_url", &json!({"url": format!("{root}/search")}), &scope)
            .expect("打开搜索页失败");
        let body = browser_read_until(&mut bridge, "WALI 搜索索引", "搜索页").unwrap();
        let search = browser_capture(&bridge, &format!("{root}/search"), "WALI 搜索索引", &body).unwrap();
        assert_eq!(search.title, "WALI 搜索索引");
        println!("browser sources: 搜索页已读取（AX 文字，{} 字）", body.chars().count());

        // 2. Source A in the first tab.
        bridge
            .call("open_url", &json!({"url": format!("{root}/source-a")}), &scope)
            .expect("打开来源甲失败");
        let body = browser_read_until(&mut bridge, "来源甲专属标记", "来源甲").unwrap();
        let page_a = browser_capture(&bridge, &format!("{root}/source-a"), "WALI 来源甲", &body).unwrap();
        assert_eq!(page_a.facts.get("价格").map(String::as_str), Some("199 元"));
        assert_eq!(page_a.facts.get("版本").map(String::as_str), Some("3.2"));

        // 3. Source B opens in another tab; switch back and forth by tab
        //    title, then close B and locate A again.
        bridge
            .call("open_url", &json!({"url": format!("{root}/source-b")}), &scope)
            .expect("打开来源乙失败");
        let body = browser_read_until(&mut bridge, "来源乙专属标记", "来源乙").unwrap();
        let page_b = browser_capture(&bridge, &format!("{root}/source-b"), "WALI 来源乙", &body).unwrap();
        assert_eq!(page_b.facts.get("价格").map(String::as_str), Some("219 元"));
        let listed = bridge
            .call("browser_tabs", &json!({"action":"list"}), &scope)
            .expect("列出标签页失败");
        assert!(
            listed.contains("WALI 来源甲") && listed.contains("WALI 来源乙"),
            "标签页列表缺少来源页：{listed}"
        );
        let switched = bridge
            .call(
                "browser_tabs",
                &json!({"action":"switch","title":"WALI 来源甲"}),
                &scope,
            )
            .expect("切换回来源甲失败");
        println!("browser sources: {switched}");
        let body = browser_read_until(&mut bridge, "来源甲专属标记", "切回来源甲").unwrap();
        let title_now = controls::observe::focused_window(bridge.pid)
            .map(|state| state.title)
            .unwrap_or_default();
        browse::ensure_fresh(&page_a, &title_now, &body).expect("切回来源甲后的内容应与之前一致");
        assert_eq!(body.trim(), page_a.text);
        let back = bridge
            .call(
                "browser_tabs",
                &json!({"action":"switch","title":"WALI 来源乙"}),
                &scope,
            )
            .expect("切换回来源乙失败");
        println!("browser sources: {back}");
        browser_read_until(&mut bridge, "来源乙专属标记", "切回来源乙").unwrap();
        let closed = bridge
            .call("browser_tabs", &json!({"action":"close"}), &scope)
            .expect("关闭来源乙标签页失败");
        println!("browser sources: {closed}");
        bridge
            .call(
                "browser_tabs",
                &json!({"action":"switch","title":"WALI 来源甲"}),
                &scope,
            )
            .expect("关闭后切回来源甲失败");
        browser_read_until(&mut bridge, "来源甲专属标记", "关闭后回到来源甲").unwrap();
        println!("browser sources: 两个标签页各自核验，切换读回一致，关闭来源乙后重新定位到来源甲");

        // 4. Login wall: member page shows the wall until the login route sets
        //    the session; the wall text is never used as a member fact.
        bridge
            .call("open_url", &json!({"url": format!("{root}/member")}), &scope)
            .expect("打开会员页失败");
        let body = browser_read_until(&mut bridge, "请先登录", "未登录会员页").unwrap();
        assert!(browse::login_wall(&body));
        bridge
            .call("open_url", &json!({"url": format!("{root}/login")}), &scope)
            .expect("打开登录入口失败");
        let body = browser_read_until(&mut bridge, "会员价：219 元", "登录后的会员页").unwrap();
        let member = browser_capture(&bridge, &format!("{root}/member"), "WALI 会员资料", &body).unwrap();
        assert_eq!(member.facts.get("会员价").map(String::as_str), Some("219 元"));
        assert!(!browse::login_wall(&body));
        bridge
            .call(
                "browser_tabs",
                &json!({"action":"switch","title":"WALI 来源甲"}),
                &scope,
            )
            .expect("登录验证后切回来源甲失败");
        browser_read_until(&mut bridge, "来源甲专属标记", "返回来源甲").unwrap();
        println!("browser sources: 登录前仅见登录提示，登录后读到会员资料");

        // 5. One conflict and one agreement across sources, source URLs kept
        //    on every row of the delivered table.
        let rows = browse::compare(&[page_a.clone(), page_b.clone()]);
        let price = rows.iter().find(|row| row.item == "价格").expect("缺少价格对比");
        assert_eq!(price.agreement, browse::Agreement::Conflict);
        let version = rows.iter().find(|row| row.item == "版本").expect("缺少版本对比");
        assert_eq!(version.agreement, browse::Agreement::Same);
        let table = browse::table_args("浏览器来源核对", &[page_a.clone(), page_b.clone()]);
        let dir = std::env::temp_dir().join(format!("wali-browse-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let table_cancel = Cancel::default();
        let lease = table_cancel.begin_action().expect("无法申请建表票据");
        let table_path = crate::documents::workbook::create_table_for_action(&table, &dir, &table_cancel, lease)
            .expect("来源核对表写入失败");
        let verified = xlsx_contains(
            &table_path,
            &[
                "来源链接",
                "冲突（需人工核实）",
                &format!("{root}/source-a"),
                &format!("{root}/source-b"),
            ],
        )
        .unwrap();
        assert!(verified, "来源核对表未保存来源链接或冲突结论");
        println!(
            "browser sources: 发现 1 处冲突（价格 199 元 vs 219 元），来源链接逐行写入 {}",
            table_path.display()
        );
        let _ = std::fs::remove_file(&table_path);
        let _ = std::fs::remove_dir(&dir);

        // 6. Page changes: the earlier source-A snapshot is refused until a
        //    fresh read locates the new content.
        crate::services::model::block_on(async {
            reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(2))
                .build()
                .unwrap()
                .get(format!("{root}/mutate"))
                .send()
                .await
                .unwrap();
        });
        bridge
            .call("open_url", &json!({"url": format!("{root}/source-a?fresh=1")}), &scope)
            .expect("重新定位来源甲失败");
        let body = browser_read_until(&mut bridge, "版本：3.3", "来源甲更新后").unwrap();
        let title_now = controls::observe::focused_window(bridge.pid)
            .map(|state| state.title)
            .unwrap_or_default();
        let stale = browse::ensure_fresh(&page_a, &title_now, &body);
        assert!(stale.is_err(), "页面变化后旧快照必须被拒绝");
        let fresh = browser_capture(&bridge, &format!("{root}/source-a"), "WALI 来源甲", &body).unwrap();
        assert_eq!(fresh.facts.get("版本").map(String::as_str), Some("3.3"));
        println!("browser sources: 页面变化后旧快照被拒绝，重新定位读到版本 3.3");

        // 7. Download collisions never overwrite.
        let downloads = std::env::temp_dir().join(format!("wali-browse-dl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&downloads);
        let first = browse::save_download(&downloads, "核对.csv", b"a").unwrap();
        let second = browse::save_download(&downloads, "核对.csv", b"b").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"a");
        assert_eq!(std::fs::read(&second).unwrap(), b"b");
        let _ = std::fs::remove_dir_all(&downloads);
        println!("browser sources: 同名下载分别保存为「核对.csv」与「核对 (1).csv」，原文件未覆盖");

        bridge.call("ui_inspect", &json!({}), &scope).ok();
        cleanup_tabs(&mut bridge);
        println!(
            "浏览器来源追踪验证通过：搜索 → 两个标签页来源 → 登录态 → 冲突表（含逐行来源）→ 页面变化重定位 → 同名下载不覆盖"
        );
    });
    let start = Instant::now();
    while !worker.is_finished() && start.elapsed().as_secs() < 90 {
        let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.01f64];
        let _: () = msg_send![run,runUntilDate:until];
        a.tick();
    }
    assert!(worker.is_finished(), "浏览器来源追踪检查超时");
    if let Err(panic) = worker.join() {
        let message = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_else(|| "浏览器来源追踪检查失败".into());
        eprintln!("{message}");
        std::process::exit(1);
    }
}
