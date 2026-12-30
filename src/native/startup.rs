// [INPUT]: 命令行参数与AppKit。
// [OUTPUT]: 启动主循环或指定验收场景。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
static CLI_ARGS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

// Effective command line for this process: real argv, or the arguments an
// automated caller delivered through the LaunchServices request file. Any
// mode check must ask here rather than std::env::args().
pub(crate) fn cli_args() -> &'static [String] {
    CLI_ARGS.get().map(Vec::as_slice).unwrap_or(&[])
}

pub(crate) fn launch_args() -> Vec<String> {
    // LaunchServices may prepend -psn_0_* when an app bundle is opened from
    // Finder/open; it is not a user argument.
    std::env::args().filter(|a| !a.starts_with("-psn_")).collect()
}

// A request launched through LaunchServices has no terminal attached; send
// both streams to the file the caller asked for so output stays observable.
fn redirect_output(path: &str) {
    unsafe extern "C" {
        fn dup2(old: i32, new: i32) -> i32;
    }
    use std::os::fd::AsRawFd;
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
    else {
        return;
    };
    unsafe {
        dup2(file.as_raw_fd(), 1);
        dup2(file.as_raw_fd(), 2);
    }
}

pub fn run() {
    install_panic_hook();
    unsafe {
        objc2::rc::autoreleasepool(|_| {
            let mut cli = launch_args();
            if cli.len() == 1 {
                if let Some(request) = launch_request::take() {
                    for (key, value) in &request.env {
                        std::env::set_var(key, value);
                    }
                    if let Some(path) = &request.stdout {
                        redirect_output(path);
                    }
                    cli.extend(request.args);
                }
            }
            let _ = CLI_ARGS.set(cli.clone());
            let arg = |i: usize| cli.get(i).map(String::as_str);
            if cli.iter().any(|s| s == "--check-permissions") {
                let report = format!(
                    "ax_trusted={} ax_usable={} post_events={} pid={}",
                    controls::trusted(),
                    controls::usable(),
                    controls::event_access(),
                    std::process::id()
                );
                // Find the output path after the flag: LaunchServices can
                // insert its own arguments, so positions are not guaranteed.
                let target = cli
                    .iter()
                    .position(|s| s == "--check-permissions")
                    .and_then(|i| cli.get(i + 1));
                if let Some(path) = target {
                    std::fs::write(path, &report).expect("无法写入权限诊断结果");
                } else {
                    println!("{report}");
                }
                return;
            }
            if cli.iter().any(|s| s == "--show-data-flows") {
                println!("{}", crate::diagnostics::dataflow::text_summary());
                println!(
                    "{}",
                    crate::diagnostics::dataflow::inventory_text(&crate::diagnostics::dataflow::support_dir())
                );
                return;
            }
            if arg(1) == Some("--check-presentation") {
                let root = navigation::test_dir();
                std::fs::create_dir(&root).expect("无法创建演示文稿验证目录");
                return crate::documents::presentation::check(&root).expect("演示文稿写入核验失败");
            }
            if arg(1) == Some("--check-excel-edit") {
                let root = navigation::test_dir();
                std::fs::create_dir_all(&root).expect("无法创建表格编辑验证目录");
                return crate::documents::workbook_edit::check(&root).expect("已有工作簿编辑核验失败");
            }
            if arg(1) == Some("--check-excel-cells") {
                let root = navigation::test_dir().join("excel-cells");
                std::fs::create_dir_all(&root).expect("无法创建 Excel 验证目录");
                crate::documents::workbook_edit::check_cells(&root).expect("Excel 单元格编辑核验失败");
                return;
            }
            if arg(1) == Some("--check-word-document") {
                let root = navigation::test_dir().join("word-document");
                std::fs::create_dir_all(&root).expect("无法创建 Word 验证目录");
                crate::documents::word::check(&root).expect("Word 文档创建核验失败");
                return;
            }
            if arg(1) == Some("--check-window-binding") {
                let fixture = cli.get(2).cloned().unwrap_or_default();
                if let Err(error) = workflow::check_window_binding(&fixture) {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
                return;
            }
            if arg(1) == Some("--check-office-window-binding") {
                if let Err(error) = workflow::check_office_window_binding() {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
                return;
            }
            if arg(1) == Some("--ax-dump") {
                let pid: i32 = cli.get(2).expect("pid").parse().expect("pid");
                let limit: usize = cli.get(3).and_then(|s| s.parse().ok()).unwrap_or(3000);
                let needle = cli.get(4).cloned().unwrap_or_default();
                let out = cli.get(5).cloned();
                return controls::dump_tree(pid, limit, &needle, out.as_deref());
            }
            if arg(1) == Some("--input-check") {
                return voice::input::diagnostic();
            }
            if arg(1) == Some("--check-doubao") {
                let key = cli.get(2).map(String::as_str).unwrap_or("");
                let wav = cli.get(3).map(String::as_str);
                crate::realtime::doubao::diagnostic(key, wav);
                return;
            }
            if cli.iter().any(|s| s == "--vision-bench") {
                return vision_bench::bench();
            }
            let app: Obj = msg_send![class!(NSApplication), sharedApplication];
            let _: Bool = msg_send![app,setActivationPolicy:0isize];
            if arg(1) == Some("--settings-preview") && cli.iter().any(|s| s == "--dark") {
                let dark: Obj = msg_send![class!(NSAppearance), appearanceNamed:&*ns("NSAppearanceNameDarkAqua")];
                let _: () = msg_send![app,setAppearance:dark];
            }
            menus(app);
            video::register();
            let mut a = ui::build();
            events::idle_pump();
            if matches!(
                arg(1),
                Some("--check-bili-live" | "--check-home-live" | "--check-wallpaper-live")
            ) {
                let home = arg(1) == Some("--check-home-live");
                a.headless = true;
                a.settings.speak_enabled = false;
                let (request, expected) = if arg(1) == Some("--check-wallpaper-live") {
                    ("打开一个壁纸网站，下载一张花花草草的壁纸到本地", "已保存 3840")
                } else if home {
                    ("打开终端，输入指令看一下家目录下有哪些文件", "已在终端列出家目录")
                } else {
                    ("用内置播放器打开哔哩哔哩，随便播放一个视频", "已核实同一视频正在播放")
                };
                a.submit(request.into());
                assert!(a.guided.is_some());
                let start = Instant::now();
                while a.job.is_some() && start.elapsed().as_secs() < 65 {
                    let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
                    let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.025f64];
                    let _: () = msg_send![run,runUntilDate:until];
                    a.tick();
                }
                println!("实机验收 {:?} {}", a.last_reply, text(a.status));
                assert!(a.job.is_none() && a.last_reply.as_deref().is_some_and(|s| s.starts_with(expected)));
                return;
            }
            if arg(1) == Some("--check-guided") {
                return a.check_guided();
            }
            if arg(1) == Some("--check-duplex") {
                return a.check_duplex();
            }
            if arg(1) == Some("--check-voice-continuation") {
                return a.check_voice_continuation();
            }
            if arg(1) == Some("--check-task-presentation") {
                return a.check_task_presentation();
            }
            if matches!(
                arg(1),
                Some("--check-screen-read" | "--check-browser-excel" | "--check-browser-ppt")
            ) {
                return workflow::check_ui_loop(&mut a, cli.get(2).cloned(), false);
            }
            if arg(1) == Some("--check-vision-targets") {
                let fixture = cli.get(2).cloned().unwrap_or_default();
                let mode = cli.get(3).cloned().unwrap_or_else(|| "standard".into());
                workflow::check_vision_targets(&fixture, &mode);
                return;
            }
            if arg(1) == Some("--check-browser-sources") {
                return workflow::check_browser_sources(&mut a, cli.get(2).cloned());
            }
            if arg(1) == Some("--check-realtime-voice") {
                let script = cli
                    .get(2)
                    .cloned()
                    .unwrap_or_else(|| "scripts/realtime_gateway.py".into());
                workflow::check_realtime_voice(&script);
                return;
            }
            if arg(1) == Some("--check-guidance") {
                let fixture = cli.get(2).cloned().unwrap_or_default();
                workflow::check_guidance(&mut a, &fixture);
                return;
            }
            if arg(1) == Some("--check-chinese-adaptation") {
                let fixture = cli.get(2).cloned().unwrap_or_default();
                let output = cli.get(3).cloned();
                workflow::check_chinese_adaptation(&mut a, &fixture, output.as_deref());
                return;
            }
            if arg(1) == Some("--check-dataflow") {
                let workdir = cli.get(2).cloned().unwrap_or_default();
                workflow::check_dataflow(&mut a, &workdir);
                return;
            }
            if arg(1) == Some("--check-focus-observation") {
                let fixture = cli.get(2).expect("需要本地测试页面地址");
                return workflow::check_ui_loop(&mut a, Some(fixture.clone()), true);
            }
            if matches!(arg(1), Some("--check-ui-loop" | "--check-ppt-delivery")) {
                return workflow::check_ui_loop(&mut a, None, false);
            }
            if arg(1) == Some("--run") {
                let out = std::path::PathBuf::from(cli.get(2).expect("输出文件路径"));
                let tasks: Vec<String> = cli.iter().skip(3).cloned().collect();
                if tasks.is_empty() {
                    eprintln!("用法: --run 输出文件 任务1 [任务2 ...]");
                    std::process::exit(2);
                }
                return a.run_tasks(&out, &tasks);
            }
            if let Some(
                kind @ ("--check-open-excel"
                | "--check-open-powerpoint"
                | "--check-open-waliapi"
                | "--check-open-chrome"
                | "--check-open-codex"
                | "--check-open-browser"
                | "--check-open-baidu"
                | "--check-doubao-desktop"),
            ) = arg(1)
            {
                return navigation::check_open(&mut a, kind);
            }
            if arg(1) == Some("--check-document") || navigation::chart_check() {
                return navigation::check_document(&mut a);
            }
            if arg(1) == Some("--settings-preview") {
                return a.preview_surfaces(cli.get(2).expect("folder"));
            }
            a.headless = cli.iter().any(|s| s == "--bench" || s == "--smoke");
            if cli.iter().any(|s| s == "--bench") {
                return events::bench(a);
            }
            a.tick();
            if cli.iter().any(|x| x == "--smoke") {
                a.settings.speak_enabled = false;
                a.settings.smoke();
                voice::smoke_pcm();
                a.handle(9);
                a.toggle_compact();
                a.toggle_compact();
                let test = a.session.begin("你好".into()).0;
                a.tx.send(Event::Delta(test, "你好".into())).unwrap();
                a.tx.send(Event::Reply(test, Ok("你好".into()))).unwrap();
                a.tick();
                assert!(!a.streaming && !a.session.busy);
                a.demo.active = true;
                a.submit("勾选 自动保存，然后点击 预览，然后等待 预览完成".into());
                let start = Instant::now();
                while a.job.is_some() && start.elapsed().as_secs() < 4 {
                    a.tick();
                    let enabled: Bool = msg_send![a.confirm, isEnabled];
                    assert!(!enabled.as_bool(), "actions must never wait for a click");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                assert_eq!(text(a.demo.result), "预览完成");
                assert!(text(a.status).contains("已处理 3 步"));
                println!("3-step practice verified without confirmations");
                a.submit("切换到 Safari，然后点击 预览".into());
                assert!(a.job.is_none() && a.switching.is_none());
                assert!(text(a.status).contains("退出练习"));
                a.submit("定位 自动保存，然后定位 预览".into());
                let start = Instant::now();
                while a.job.is_some() && start.elapsed().as_secs() < 2 {
                    a.tick();
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                assert_eq!(a.last_label.as_ref().map(|x| x.1.as_str()), Some("预览"));
                a.submit("点击它".into());
                let start = Instant::now();
                while a.job.is_some() && start.elapsed().as_secs() < 2 {
                    a.tick();
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                assert_eq!(text(a.demo.result), "预览完成");
                assert!(text(a.status).contains("已处理 1 步"));
                a.stop();
                assert!(a.last_label.is_none());
                println!("follow-up press and isolated practice verified");
                let old = a.session.begin("上一轮".into()).0;
                a.tx.send(Event::Speech(a.mic, vec!["定位 预览".into()], false))
                    .unwrap();
                a.tx.send(Event::Reply(old, Ok("过时回答".into()))).unwrap();
                a.tick();
                // A partial never cancels an in-flight answer; it only previews,
                // and the current reply still finishes.
                assert!(!a.session.busy && a.session.revision == old && a.utterance.is_some());
                a.stop();
                println!("partial speech previews without interrupting the answer");
                set(a.entry, "");
                a.tx.send(Event::Speech(a.mic, vec!["点击".into()], false)).unwrap();
                a.tick();
                assert_eq!(text(a.entry), "点击");
                set(a.entry, "我的修改");
                a.tx.send(Event::Speech(a.mic, vec!["点击预览".into()], true)).unwrap();
                a.tick();
                assert_eq!(text(a.entry), "我的修改");
                assert!(a.job.is_none() && a.utterance.is_none());
                println!("inline transcript verified, manual edits override late speech");
                for existing in ["", "手写内容"] {
                    set(a.entry, existing);
                    let id = a.mic;
                    a.tx.send(Event::Speech(id, vec!["点击预".into()], false)).unwrap();
                    a.tx.send(Event::SpeechError(id, "请重新开麦 · 1101".into())).unwrap();
                    a.tx.send(Event::Speech(id, vec!["点击预览".into()], true)).unwrap();
                    a.tick();
                    assert_eq!(text(a.entry), if existing.is_empty() { "点击预" } else { existing });
                    assert!(a.job.is_none() && !a.mic_on && a.utterance.is_none());
                    assert!(text(a.status).contains("1101"));
                }
                set(a.entry, "");
                println!("speech errors preserve drafts and reject stale finals");

                a.submit("等待 不存在".into());
                let speech_id = a.mic;
                a.tx.send(Event::Speech(speech_id, vec!["五".into()], true)).unwrap();
                a.tick();
                assert!(a.job.is_some() && a.utterance.is_none() && text(a.entry).is_empty());
                assert!(!a.session.busy);
                println!("isolated numeric speech leaves the current task running");
                a.moving(8., 0.);
                assert!(a.suspended.is_some() && a.job.is_none());
                a.handle(17);
                assert!(a.suspended.is_none() && a.job.is_some());
                a.stop();
                a.tick();
                assert!(a.job.is_none() && a.suspended.is_none());
                println!("takeover, resume, stop verified");
                a.submit("等待 不存在".into());
                a.tx.send(Event::Speech(a.mic, vec!["嗯".into()], true)).unwrap();
                a.tick();
                assert!(a.job.is_some() && !a.session.busy);
                a.submit("好的".into());
                assert!(a.job.is_some() && a.session.queued() == 0);
                a.submit("然后定位 预览".into());
                assert!(a.job.is_some() && a.session.queued() == 1);
                a.submit("停止".into());
                assert!(a.job.is_none() && a.session.queued() == 1 && a.session.queue_held);
                a.advance_queue();
                assert!(a.job.is_none());
                a.handle(830);
                assert!(!a.session.has_queued());
                let menu: Retained<AnyObject> = msg_send![class!(NSMenu), new];
                a.populate_menu(Retained::as_ptr(&menu) as Obj);
                let count: isize = msg_send![&*menu, numberOfItems];
                assert!(count >= 7);
                println!("noise ignored and follow-ups queued in order");
                a.demo.active = true;
                set(a.demo.result, "");
                a.submit("取消勾选 自动保存，然后点击 预览".into());
                let start = Instant::now();
                while a.job.is_some() && start.elapsed().as_secs() < 2 {
                    a.tick();
                    let enabled: Bool = msg_send![a.confirm, isEnabled];
                    assert!(!enabled.as_bool());
                    std::thread::sleep(std::time::Duration::from_millis(3));
                }
                let checked: isize = msg_send![a.demo.check, state];
                assert_eq!(checked, 0);
                assert_eq!(text(a.demo.result), "预览完成");
                a.stop();
                a.demo.active = false;
                println!("unchecked practice executed straight through");
                a.demo.active = false;
                a.handle(6);
                a.add("测试", "初始化");
                a.stop();
                a.tick();
                a.clear_log();
                a.add("你", "搜索并整理到桌面 md");
                a.begin_job();
                a.job.as_mut().unwrap().agent = true;
                a.add("智能体 · 调用", r#"web_search {"query":"示例"}"#);
                let revision = a.session.revision;
                a.moving(8., 0.);
                a.passive_input("检测到滚轮操作");
                assert!(a.job.is_some() && a.session.revision == revision);
                a.takeover("检测到键盘输入");
                assert!(a.job.is_none() && a.session.revision != revision);
                assert!(text(a.status).contains("检测到键盘输入"));
                a.transcript.borrow().check_interrupted();
                println!("background search ignores motion and scroll, explicit takeover leaves no completed step");
                println!("native UI initialized");
                return;
            }
            a.install_tray();
            let w = a.w;
            let delegate: Obj = msg_send![a.entry, target];
            let _: () = msg_send![app,setDelegate:delegate];
            let tx = a.tx.clone();
            APP.with(|s| *s.borrow_mut() = Some(a));
            let timer = RcBlock::new(move |_: Obj| dispatch(|a| a.tick()));
            let _: Obj =
                msg_send![class!(NSTimer),scheduledTimerWithTimeInterval:0.025f64,repeats:Bool::YES,block:&*timer];
            // Global mouse events contain no keyboard text. Do not enqueue high-frequency motion.
            let mouse = RcBlock::new(move |e: Obj| {
                if controls::own_event(e) {
                    return;
                }
                let kind: usize = msg_send![e, type];
                dispatch(|a| {
                    if kind == 5 {
                        if a.job.is_some() {
                            let dx: f64 = msg_send![e, deltaX];
                            let dy: f64 = msg_send![e, deltaY];
                            a.moving(dx, dy)
                        }
                    } else if kind == 22 {
                        a.passive_input("检测到滚轮操作")
                    } else {
                        a.passive_input("检测到鼠标按下或拖动")
                    }
                });
            });
            let mask: usize = (1 << 1) | (1 << 3) | (1 << 5) | (1 << 6) | (1 << 7) | (1 << 22) | (1 << 25);
            let _: Obj = msg_send![class!(NSEvent),addGlobalMonitorForEventsMatchingMask:mask,handler:&*mouse];
            let global = RcBlock::new(move |e: Obj| {
                if controls::own_event(e) {
                    return;
                }
                let code: u16 = msg_send![e, keyCode];
                let flags: usize = msg_send![e, modifierFlags];
                if code != 49 || flags & 0x60000 != 0x60000 {
                    dispatch(|a| a.passive_input("检测到键盘输入"));
                }
                if code == 53 {
                    let _ = tx.send(Event::Escape);
                }
                if code == 49 && flags & 0x60000 == 0x60000 {
                    let _ = tx.send(Event::Hot);
                }
            });
            let _: Obj = msg_send![class!(NSEvent),addGlobalMonitorForEventsMatchingMask:1024usize,handler:&*global];
            let local = RcBlock::new(move |e: Obj| -> Obj {
                let code: u16 = msg_send![e, keyCode];
                let flags: usize = msg_send![e, modifierFlags];
                if code == 53 {
                    dispatch(|a| {
                        if a.archive.visible {
                            a.handle(51);
                            return;
                        }
                        if a.island.state == Surface::Config {
                            a.configure(18);
                            return;
                        }
                        if a.esc.is_some_and(|t| t.elapsed().as_secs() < 1) {
                            a.stop();
                            a.esc = None
                        } else {
                            a.esc = Some(Instant::now())
                        }
                    });
                    return NIL;
                }
                if code == 49 && flags & 0x60000 == 0x60000 {
                    dispatch(|a| a.show_window(island::Surface::Chat));
                    return NIL;
                }
                if flags & 0x100000 != 0 {
                    match code {
                        47 => dispatch(|a| a.handle(17)),
                        2 => dispatch(|a| {
                            if a.island.state != Surface::Config {
                                a.handle(4)
                            }
                        }),
                        12 => dispatch(|a| a.handle(11)),
                        43 => dispatch(|a| a.handle(3)),
                        _ => return e,
                    }
                    return NIL;
                }
                // Key events delivered to Oriwake's own window belong to its
                // input box and controls. Typing or sending a follow-up here
                // must never be mistaken for taking over another app.
                e
            });
            let _: Obj = msg_send![class!(NSEvent),addLocalMonitorForEventsMatchingMask:1024usize,handler:&*local];
            let seen: Bool = msg_send![defaults(),boolForKey:&*ns("oriwakeWelcomed")];
            if !seen.as_bool() {
                let _: () = msg_send![defaults(),setBool:Bool::YES,forKey:&*ns("oriwakeWelcomed")];
                let _: () = msg_send![w,makeKeyAndOrderFront:NIL];
                let _: () = msg_send![app,activateIgnoringOtherApps:Bool::YES];
            }
            let _: () = msg_send![app, run];
        })
    }
}
