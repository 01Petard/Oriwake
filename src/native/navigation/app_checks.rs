// [INPUT]: 应用启动回执与文档样例。
// [OUTPUT]: 验证打开应用和生成文档。
// [POS]: 由 native/navigation.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

pub(in crate::native) fn chart_check() -> bool {
    cli_args().get(1).map(String::as_str) == Some("--check-excel-chart")
}
pub(in crate::native) fn excel_delivery_check() -> bool {
    cli_args().get(1).map(String::as_str) == Some("--check-browser-excel")
}

pub(in crate::native) fn test_dir() -> PathBuf {
    std::env::temp_dir().join(format!("wali-doc-check-{}", std::process::id()))
}
pub(in crate::native) fn test_chart_title() -> String {
    format!("上半年各渠道销量-{}", std::process::id())
}

#[cfg(test)]
mod switch_tests {
    use super::*;

    #[test]
    fn installed_editors_resolve_without_launching_apps() {
        let names = installed_names("IDE");
        assert!(unsafe { editor_path("Terminal") }.is_err());
        for name in &names {
            assert!(unsafe { editor_path(name) }.unwrap().is_dir());
        }
        if PathBuf::from("/Applications/IntelliJ IDEA.app").exists() {
            assert!(names.iter().any(|name| name == "IntelliJ IDEA"));
            unsafe {
                assert_eq!(installed("IDEA").unwrap(), editor_path("IntelliJ IDEA").unwrap());
            }
        }
    }
    #[test]
    fn terminal_window_problems_stop_immediately_and_readiness_polls() {
        assert_eq!(
            window_problem_action("[BLOCKED_APP_NOT_FOUND] 目标应用已退出"),
            WindowProblem::Terminal
        );
        assert_eq!(
            window_problem_action("[BLOCKED_PERMISSION_AX] 需要辅助功能权限"),
            WindowProblem::Terminal
        );
        assert_eq!(
            window_problem_action("[BLOCKED_SCREEN_LOCKED] 屏幕已锁定"),
            WindowProblem::Terminal
        );
        assert_eq!(
            window_problem_action("[BLOCKED_WINDOW_NOT_READY] 暂无窗口"),
            WindowProblem::Wait
        );
    }

    #[test]
    fn only_an_explicit_locked_flag_is_locked() {
        assert!(screen_lock_state(Some(true)));
        assert!(!screen_lock_state(Some(false)));
        assert!(!screen_lock_state(None));
    }
}
// Use an isolated temporary Desktop so tests never alter the user's files.
pub(in crate::native) unsafe fn check_document(a: &mut App) {
    let dir = test_dir();
    std::fs::create_dir(&dir).unwrap();
    a.headless = true;
    a.demo.active = false;
    a.settings.speak_enabled = false;
    set(
        a.entry,
        if chart_check() {
            "打开 excel 做个漂亮的图表，任意数据"
        } else {
            "在我的电脑桌面打开一个能编辑的文件吧，在里边写一些内容，你随意写就行"
        },
    );
    a.handle(1);
    assert!(a.http.is_none() && a.job.is_some());
    let start = Instant::now();
    while a.job.is_some() && start.elapsed().as_secs() < 15 {
        let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.01f64];
        let _: () = msg_send![run,runUntilDate:until];
        a.tick();
    }
    if chart_check() {
        let file = dir.join(format!("{}.xlsx", test_chart_title()));
        println!(
            "{} · {:?} · {} ms",
            file.display(),
            a.last_action,
            start.elapsed().as_millis()
        );
        assert!(
            file.is_file()
                && a.job.is_none()
                && a.last_action
                    .as_deref()
                    .is_some_and(|s| s.contains("已在 Microsoft Excel 打开")
                        || (!controls::ax_ready() && s.contains("已提交给 Microsoft Excel")))
        );
        return;
    }
    let file = dir.join("Oriwake 随笔.txt");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        crate::documents::document::SAMPLE
    );
    assert!(
        a.job.is_none() && text(a.status).contains("文本编辑已激活") && a.pid == active(),
        "{}",
        text(a.status)
    );
    println!("{} · {}", file.display(), text(a.status));
    if controls::ax_ready() {
        controls::pilot::verify_editor(a.pid, &file);
        let view = controls::observe::read(a.pid, &crate::task::Cancel::default(), true).unwrap();
        assert!(view.matches_text(crate::documents::document::SAMPLE));
        assert!(!view.summary.contains("给未来的自己"));
        println!("TextEdit: focused field verified locally, value absent from model input");
    }
    let material = "## 本地测试资料\n\n- 搜索结果原文。\n";
    a.session.remember(
        "打开电脑浏览器，搜索Oriwake测试样本。",
        &format!(
            "{}{}",
            crate::desktop::outcome::TaskOutcome::Completed.record_prefix(),
            material
        ),
    );
    a.submit("把资料保存到我的电脑桌面，新的 md".into());
    assert!(a.http.is_none() && a.job.as_ref().is_some_and(|job| !job.agent));
    let start = Instant::now();
    while a.job.is_some() && start.elapsed().as_secs() < 12 {
        let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.01f64];
        let _: () = msg_send![run,runUntilDate:until];
        a.tick();
    }
    let saved = std::fs::read_to_string(dir.join("Oriwake测试样本资料.md")).unwrap();
    assert_eq!(saved, material.trim());
    assert!(a.job.is_none() && text(a.status).contains("文本编辑已激活"));
    println!("previous search answer exported as Markdown without model or browser search");
}

// Explicit integration check. Exercise the same action as Return in the composer.
pub(in crate::native) unsafe fn check_open(a: &mut App, kind: &str) {
    let (command, name, expected) = match kind {
        "--check-open-excel" => {
            for (short, full) in [
                ("excel", "Microsoft Excel"),
                ("Word", "Microsoft Word"),
                ("PowerPoint", "Microsoft PowerPoint"),
                ("WebStorm", "WebStorm"),
            ] {
                if PathBuf::from(format!("/Applications/{full}.app")).exists() {
                    assert_eq!(installed(short).unwrap(), installed(full).unwrap());
                    assert_eq!(installed_names(short).first().map(String::as_str), Some(full));
                }
            }
            ("打开 excel", "Excel", Some("com.microsoft.excel"))
        }
        "--check-open-powerpoint" => ("打开 PowerPoint", "PowerPoint", Some("com.microsoft.powerpoint")),
        "--check-open-chrome" => ("打开 Google 浏览器", "Google 浏览器", Some("com.google.chrome")),
        "--check-open-codex" => ("打开 Codex", "Codex", Some("com.openai.codex")),
        "--check-open-baidu" => ("打开浏览器打开百度", DEFAULT_BROWSER, None),
        "--check-open-browser" => ("打开我的浏览器", DEFAULT_BROWSER, None),
        "--check-doubao-desktop" => ("你好，打开电脑浏览器。", DEFAULT_BROWSER, None),
        "--check-open-waliapi" => ("你好打开瓦砾一片", "瓦砾一片", Some("waliapi")),
        _ => unreachable!(),
    };
    if kind == "--check-doubao-desktop" {
        use crate::realtime::doubao::VoiceEvent;
        a.headless = true;
        a.demo.active = false;
        a.settings.speak_enabled = false;
        a.doubao_event(VoiceEvent::UserStarted);
        a.doubao_event(VoiceEvent::UserDone(command.into()));
        assert!(a.job.is_none(), "最终转写不能绕过语音模型直接启动桌面任务");
        a.doubao_event(VoiceEvent::FunctionCall {
            call_id: "mismatched-check".into(),
            name: crate::realtime::doubao::TOOL_NAME.into(),
            arguments: r#"{"instruction":"打开另一个应用"}"#.into(),
        });
        assert!(a.job.is_none(), "工具参数与最终转写不一致时不能启动桌面任务");
        println!("豆包桌面入口已核验：无自动派发，拒绝不匹配工具调用");
        return;
    }
    if kind != "--check-open-baidu" {
        assert_eq!(route(command), Route::Sequence);
    }
    let path = installed(name).expect("应用未安装或名称不唯一");
    if let Some(expected) = expected {
        assert!(bundle_rank(&path, expected, expected, "").is_some());
    }
    if kind == "--check-open-waliapi" {
        assert_eq!(path, PathBuf::from("/Applications/WaLiAPI.app"));
    }
    if kind == "--check-open-codex" {
        assert_eq!(installed("ChatGPT").unwrap(), path);
        assert_eq!(installed("com.openai.codex").unwrap(), path);
        println!(
            "codex aliases verified: Codex = ChatGPT = com.openai.codex -> {}",
            path.display()
        );
    }
    a.headless = true;
    a.demo.active = false;
    a.settings.speak_enabled = false;
    set(a.entry, command);
    a.handle(1);
    assert!(a.job.is_some() && !a.session.busy && a.http.is_none());
    let start = Instant::now();
    while a.job.is_some() && start.elapsed().as_secs() < 12 {
        if kind == "--check-open-excel" {
            a.moving(10., 0.);
        }
        let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.01f64];
        let _: () = msg_send![run,runUntilDate:until];
        a.tick();
    }
    println!("local launch: {} ({} ms)", text(a.status), start.elapsed().as_millis());
    assert!(
        a.job.is_none()
            && a.player.is_none()
            && a.pid == active()
            && if kind == "--check-open-baidu" {
                text(a.status).contains("百度")
            } else {
                text(a.status).contains("已处理 1 步 · 0 步已核实 · 1 步仅确认提交")
            }
    );
    let app: Obj = msg_send![class!(NSRunningApplication),runningApplicationWithProcessIdentifier:a.pid];
    let url: Obj = msg_send![app, bundleURL];
    let file: *const NSString = msg_send![url, path];
    assert_eq!(PathBuf::from((*file).to_string()).canonicalize().unwrap(), path);
    println!("verified {} -> {}", command, path.display());
    if kind == "--check-open-browser" {
        a.submit("打开了吗？".into());
        a.submit("你是哪个，你个人".into());
        assert!(!a.session.busy && a.http.is_none() && a.job.is_none());
        let log: *const NSString = msg_send![a.log, string];
        let log = (*log).to_string();
        assert!(log.contains("上次已核实") && log.contains("Mac 桌面助手"), "{log}");
        println!("verified local result and identity replies");
        a.check_proposal();
    }
}
