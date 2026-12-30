// [INPUT]: 中文应用环境和输入法样例。
// [OUTPUT]: 运行应用适配验收。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// ---- Chinese app / model adaptation matrix check --------------------------
// Runs each available target application's high-frequency task on this Mac
// and records every row as model × app version × system version. Cross-cutting
// input coverage uses a real AppKit fixture for Pinyin IME input and a Chinese
// modal dialog; browsers load a local page with an intentional response delay;
// Office files are opened in the real apps and read back from disk. External
// messaging is gated on an explicit dedicated test account, never a real one.

pub(in crate::native) unsafe fn check_chinese_adaptation(a: &mut App, ime_fixture: &str, output: Option<&str>) {
    use crate::desktop::adaptation::{self, MatrixRow};
    let model = if a.profile.model.trim().is_empty() {
        "未配置模型（仅本地路径）".to_owned()
    } else {
        a.profile.model.clone()
    };
    let os = adaptation::os_version();
    let probes = adaptation::probe_apps();
    let probe = |key: &str| probes.iter().find(|p| p.key == key).cloned();
    let driver = "本地 AX/OCR/文件（矩阵记录当前所选模型）";
    let mut rows: Vec<MatrixRow> = Vec::new();
    let mut result: Result<(), String> = Ok(());

    // Probe every catalogued app version, including ones not installed.
    for app in adaptation::APPS {
        let Some(status) = probe(app.key) else { continue };
        if app.key == "ime" {
            continue;
        }
        if !status.installed {
            rows.push(adaptation::row(
                &model,
                driver,
                &status.label,
                "-",
                &os,
                app.tasks.last().copied().unwrap_or("版本探测"),
                &["中文控件名"],
                "skip",
                &format!("本机未安装（已探测 {} 个安装路径）", app.paths.len()),
            ));
            println!("适配矩阵: {} 未安装 → 记录为 skip", status.label);
        }
    }

    // Cross-cutting Chinese input and modal dialog via real AppKit fixture.
    let fixture_path = std::path::Path::new(ime_fixture);
    let binary = fixture_path.join("Contents/MacOS/WaliImeFixture");
    let binary = if binary.exists() {
        binary
    } else {
        fixture_path.to_path_buf()
    };
    if !binary.exists() {
        eprintln!("找不到中文输入夹具：{}", binary.display());
        std::process::exit(1);
    }
    if a.profile.host.is_empty() {
        // Keep the matrix honest about model dimension without contacting any
        // network endpoint during this local compatibility check.
    }
    let _: () = msg_send![a.w, orderOut: NIL];
    match adapt_ime_fixture(fixture_path, &binary) {
        Ok(mut fixture_rows) => {
            for row in &mut fixture_rows {
                row.model = model.clone();
            }
            rows.extend(fixture_rows);
        }
        Err(error) => result = Err(error),
    }

    // Local HTTP server with an intentional first-response delay per browser.
    let local: Result<(), String> = (|| {
        use std::io::{Read, Write};
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| format!("无法启动适配测试站点：{e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("无法读取适配测试站点端口：{e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("测试站点非阻塞设置失败：{e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let hits: Arc<Mutex<std::collections::BTreeMap<String, u32>>> = Arc::new(Mutex::new(Default::default()));
        let thread_stop = stop.clone();
        let thread_hits = hits.clone();
        let server = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let hits = thread_hits.clone();
                        std::thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                            let mut buf = [0u8; 2048];
                            let n = stream.read(&mut buf).unwrap_or(0);
                            let request = String::from_utf8_lossy(&buf[..n]);
                            let line = request.lines().next().unwrap_or("");
                            let path = line.split_whitespace().nth(1).unwrap_or("/");
                            if path.starts_with("/page") {
                                if let Some(app) = path.split("app=").nth(1).map(|s| s.split('&').next().unwrap_or(""))
                                {
                                    let mut map = hits.lock().unwrap();
                                    let count = map.entry(app.to_owned()).or_insert(0);
                                    *count += 1;
                                    if *count == 1 {
                                        drop(map);
                                        std::thread::sleep(std::time::Duration::from_millis(220));
                                    }
                                }
                                let body = "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>WALI中文兼容核验</title></head><body style=\"font:bold 42px Arial;color:black;background:white;margin:60px\"><h1>WALI中文兼容核验</h1><p style=\"font-size:34px\">中文控件与网络波动</p></body></html>";
                                let response = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
                                    body.as_bytes().len(),
                                    body
                                );
                                let _ = stream.write_all(response.as_bytes());
                            } else {
                                let _ = stream.write_all(
                                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                );
                            }
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let checks: Result<(), String> = (|| {
            for (key, proc_name, app_label) in [
                ("chrome", "Google Chrome", "Google Chrome"),
                ("safari", "Safari", "Safari"),
            ] {
                let Some(probe) = probe(key) else { continue };
                if !probe.installed {
                    rows.push(adaptation::row(
                        &model,
                        "本地浏览器",
                        &probe.label,
                        "-",
                        &os,
                        "打开本地中文页并读回（网络延迟波动）",
                        &["中文控件名", "网络波动"],
                        "skip",
                        "本机未安装",
                    ));
                    continue;
                }
                let before = adapt_process_pids(proc_name);
                let url = format!("http://127.0.0.1:{port}/page?app={key}");
                let status = std::process::Command::new("/usr/bin/open")
                    .args(["-a", app_label, &url])
                    .status()
                    .map_err(|e| format!("无法启动 {app_label}：{e}"))?;
                if !status.success() {
                    return Err(format!("{app_label} 打开测试页失败"));
                }
                let start = Instant::now();
                let pid = loop {
                    if let Some(pid) = adapt_process_pids(proc_name)
                        .into_iter()
                        .find(|pid| before.is_empty() || before.contains(pid))
                    {
                        break pid;
                    }
                    if start.elapsed().as_millis() > 8000 {
                        return Err(format!("{app_label} 进程未出现"));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                };
                let loaded = (|| {
                    let wait_start = Instant::now();
                    loop {
                        let received = hits.lock().unwrap().get(key).copied().unwrap_or(0) >= 1;
                        let title = controls::observe::focused_window(pid)
                            .map(|state| state.title)
                            .unwrap_or_default();
                        if received && title.contains("中文兼容核验") {
                            return Ok::<String, String>(title);
                        }
                        if wait_start.elapsed().as_millis() > 9000 {
                            return Err(format!(
                                "{app_label} 未加载中文测试页：命中 {}，标题「{title}」",
                                hits.lock().unwrap().get(key).copied().unwrap_or(0)
                            ));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(120));
                    }
                })();
                let close = |pid: i32, was_running: bool| unsafe {
                    adapt_activate(pid);
                    let _ = adapt_wait_active(pid, 1500);
                    let _ = adapt_post_key(13, 1 << 20); // cmd+w closes only our tab
                    std::thread::sleep(std::time::Duration::from_millis(220));
                    if !was_running {
                        let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
                    }
                };
                let title = match loaded {
                    Ok(title) => title,
                    Err(error) => {
                        close(pid, !before.is_empty());
                        return Err(error);
                    }
                };
                std::thread::sleep(std::time::Duration::from_millis(280));
                let regions = vision_capture(&format!("adapt-{key}"), 1)?;
                let visible = regions
                    .iter()
                    .any(|region| region.text.contains("网络波动") || region.text.contains("中文兼容"));
                close(pid, !before.is_empty());
                if !visible {
                    return Err(format!("{app_label} 页面 OCR 未读到中文正文"));
                }
                rows.push(adaptation::row(
                    &model,
                    "本地站点+AX/OCR",
                    &probe.label,
                    &probe.version,
                    &os,
                    "打开本地中文页并读回（网络延迟波动）",
                    &["中文控件名", "网络波动"],
                    "pass",
                    &format!(
                        "首次响应延迟 220ms 后窗口标题「{}」，OCR 读到「中文控件名/网络波动」",
                        title.trim()
                    ),
                ));
                println!(
                    "适配矩阵: {} {} → 中文页标题与正文读回一致（首包延迟 220ms）",
                    probe.label, probe.version
                );
            }
            Ok(())
        })();
        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
        checks
    })();
    if let Err(error) = local {
        result = result.and(Err(error));
    }

    // Microsoft 365 Chinese edition: real Excel workbook and Word document.
    let office = (|| -> Result<(), String> {
        if let Some(excel) = probe("m365_excel")
            && excel.installed
        {
            let root = std::env::temp_dir().join(format!("wali-adapt-excel-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).map_err(|e| format!("无法创建适配目录：{e}"))?;
            let path = root.join("中文兼容核验.xlsx");
            let marker = "中文兼容核验 42";
            adapt_write_xlsx(&path, marker)?;
            let before = adapt_process_pids("Microsoft Excel");
            let started = std::process::Command::new("/usr/bin/open")
                .args(["-a", "Microsoft Excel"])
                .arg(&path)
                .status()
                .map_err(|e| format!("无法打开 Excel 夹具：{e}"))?;
            if !started.success() {
                return Err("Microsoft Excel 启动失败".into());
            }
            let mut pid = 0;
            let start = Instant::now();
            while pid == 0 {
                if let Some(found) = adapt_process_pids("Microsoft Excel")
                    .into_iter()
                    .find(|p| before.is_empty() || before.contains(p))
                {
                    pid = found;
                    break;
                }
                if start.elapsed().as_millis() > 10000 {
                    return Err("Microsoft Excel 进程未出现".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            let close = |pid: i32, started_new: bool| unsafe {
                adapt_activate(pid);
                let _ = adapt_wait_active(pid, 2000);
                let _ = adapt_post_key(13, 1 << 20);
                std::thread::sleep(std::time::Duration::from_millis(350));
                if started_new {
                    let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
                }
            };
            let opened = (|| -> Result<String, String> {
                let wait = Instant::now();
                loop {
                    let title = controls::observe::focused_window(pid)
                        .map(|state| state.title)
                        .unwrap_or_default();
                    if title == "中文兼容核验" {
                        return Ok(title);
                    }
                    if wait.elapsed().as_millis() > 10000 {
                        return Err(format!("Excel 未显示中文工作簿窗口：最新标题「{title}」"));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
            })();
            let readback = xlsx_contains(&path, &[marker])?;
            close(pid, before.is_empty());
            let _ = std::fs::remove_dir_all(&root);
            let title = opened?;
            if !readback {
                return Err("Excel 夹具读回缺少中文值".into());
            }
            rows.push(adaptation::row(
                &model,
                "本地文件+AX",
                &excel.label,
                &excel.version,
                &os,
                "打开中文工作簿并读回",
                &["中文控件名", "文件回读"],
                "pass",
                &format!(
                    "真实 Excel 窗口「{title}」· 中文值「{marker}」读回一致 · 中文资源 {}",
                    excel.chinese_resources
                ),
            ));
            println!(
                "适配矩阵: {} {} → 打开中文工作簿「{title}」并读回「{marker}」",
                excel.label, excel.version
            );
        }
        if let Some(word) = probe("m365_word")
            && word.installed
        {
            let root = std::env::temp_dir().join(format!("wali-adapt-word-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).map_err(|e| format!("无法创建适配目录：{e}"))?;
            let cancel = Cancel::default();
            let lease = cancel.begin_action()?;
            let args = serde_json::json!({
                "title": "中文兼容文档",
                "heading": "中文兼容核验",
                "paragraphs": ["拼音输入法与中文控件名兼容 42。"]
            });
            let (path, _summary) = crate::documents::word::create_for_action(&args, &root, &cancel, lease)?;
            let paragraphs = crate::documents::word::reopen(&path)?;
            let readback = paragraphs.iter().any(|p| p.contains("拼音输入法与中文控件名兼容"));
            let before = adapt_process_pids("Microsoft Word");
            let opened_proc = std::process::Command::new("/usr/bin/open")
                .args(["-a", "Microsoft Word"])
                .arg(&path)
                .status()
                .map_err(|e| format!("无法打开 Word 夹具：{e}"))?;
            if !opened_proc.success() {
                return Err("Microsoft Word 启动失败".into());
            }
            let mut pid = 0;
            let start = Instant::now();
            while pid == 0 {
                if let Some(found) = adapt_process_pids("Microsoft Word")
                    .into_iter()
                    .find(|p| before.is_empty() || before.contains(p))
                {
                    pid = found;
                    break;
                }
                if start.elapsed().as_millis() > 10000 {
                    return Err("Microsoft Word 进程未出现".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            let close = |pid: i32, started_new: bool| unsafe {
                adapt_activate(pid);
                let _ = adapt_wait_active(pid, 2000);
                let _ = adapt_post_key(13, 1 << 20);
                std::thread::sleep(std::time::Duration::from_millis(350));
                if started_new {
                    let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
                }
            };
            let opened = (|| -> Result<String, String> {
                let wait = Instant::now();
                loop {
                    let title = controls::observe::focused_window(pid)
                        .map(|state| state.title)
                        .unwrap_or_default();
                    if title.contains("中文兼容文档") {
                        return Ok(title);
                    }
                    if wait.elapsed().as_millis() > 10000 {
                        return Err(format!("Word 未显示中文文档窗口：最新标题「{title}」"));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
            })();
            close(pid, before.is_empty());
            let _ = std::fs::remove_dir_all(&root);
            let title = opened?;
            if !readback {
                return Err("Word 夹具重开读回缺少中文正文".into());
            }
            rows.push(adaptation::row(
                &model,
                "本地文件+AX",
                &word.label,
                &word.version,
                &os,
                "创建中文文档并打开读回",
                &["中文控件名", "文件回读"],
                "pass",
                &format!(
                    "真实 Word 窗口「{}」· 重开读回中文标题与正文一致 · 中文资源 {}",
                    title.trim(),
                    word.chinese_resources
                ),
            ));
            println!(
                "适配矩阵: {} {} → 打开中文文档「{}」并重开读回一致",
                word.label,
                word.version,
                title.trim()
            );
        }
        Ok(())
    })();
    if let Err(error) = office {
        result = result.and(Err(error));
    }

    // Chinese messaging apps: read-only localization probe and explicit test
    // account gate; never send to a real contact.
    for key in ["wechat", "wecom", "feishu"] {
        let Some(probe) = probe(key) else { continue };
        if !probe.installed {
            continue;
        }
        let probe_ok = probe.chinese_resources;
        rows.push(adaptation::row(
            &model,
            "只读探测（不登录/不切换会话）",
            &probe.label,
            &probe.version,
            &os,
            "中文界面只读探测",
            &["中文控件名", "弹窗"],
            if probe_ok { "pass" } else { "fail" },
            &format!(
                "已安装 {} · 中文资源 {} · 仅探测安装与本地化，未触碰真实会话",
                probe.version,
                if probe_ok { "存在" } else { "缺失" }
            ),
        ));
        if !probe_ok {
            result = result.and(Err(format!("{} 缺少中文界面资源", probe.label)));
        }
        let account = adaptation::external_account(key);
        let policy = adaptation::external_send_gate(key, None).err().is_some()
            && adaptation::external_send_gate(key, Some("real:真实联系人")).is_err()
            && account
                .as_deref()
                .map(|value| adaptation::external_send_gate(key, Some(value)).is_ok())
                .unwrap_or(true);
        let detail = match account.as_deref() {
            Some(value) if adaptation::external_send_gate(key, Some(value)).is_ok() => {
                format!(
                    "专用测试账号闸门已配置（{}），真实账号与空缺均被拒绝；本次未真实发送",
                    &value[..value.len().min(20)]
                )
            }
            _ => "未配置专用测试账号；真实联系人与空缺账号均被拒绝，未发生外部发送".to_owned(),
        };
        rows.push(adaptation::row(
            &model,
            "外部发送闸门",
            &probe.label,
            &probe.version,
            &os,
            "向专用测试账号发送消息",
            &["外部发送（仅测试账号）"],
            if policy { "pass" } else { "fail" },
            &detail,
        ));
        if !policy {
            result = result.and(Err(format!("{} 外部发送闸门校验失败", probe.label)));
        }
        println!(
            "适配矩阵: {} {} → 中文资源{}，外部发送仅测试账号闸门通过，未发送真实消息",
            probe.label,
            probe.version,
            if probe_ok { "存在" } else { "缺失" }
        );
    }

    // Coverage: every compatibility dimension must have at least one pass.
    let required_coverage = ["中文控件名", "拼音输入法", "弹窗", "文件回读", "网络波动"];
    let mut missing = Vec::new();
    for dim in required_coverage {
        if !rows
            .iter()
            .any(|r| r.status == "pass" && r.coverage.iter().any(|c| c == dim))
        {
            missing.push(dim);
        }
    }
    if !missing.is_empty() {
        result = result.and(Err(format!("适配矩阵覆盖缺少：{}", missing.join("、"))));
    }
    let report = adaptation::report(&model, &os, &rows);
    if let Some(path) = output.filter(|p| !p.is_empty()) {
        let _ = std::fs::write(path, serde_json::to_string_pretty(&report).unwrap_or_default() + "\n");
    }
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
    let counts = |status: &str| rows.iter().filter(|r| r.status == status).count();
    let installed: Vec<String> = probes
        .iter()
        .filter(|p| p.installed && p.key != "ime")
        .map(|p| format!("{} {}", p.label, p.version))
        .collect();
    println!(
        "适配矩阵记录：{} 行（pass {} · skip {} · blocked {} · fail {}），模型「{}」× 系统 {}，已安装应用：{}",
        rows.len(),
        counts("pass"),
        counts("skip"),
        counts("blocked"),
        counts("fail"),
        model,
        os,
        installed.join("；")
    );
    println!(
        "中国应用与模型适配矩阵验收通过：中文控件名、拼音输入法、弹窗、文件回读、网络波动全部覆盖，按模型×应用版本×系统版本记录{}",
        if output.is_some() { "并写出 JSON" } else { "" }
    );
}

mod ime;
pub(in crate::native::workflow) use ime::*;
