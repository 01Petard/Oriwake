// [INPUT]: 窗口样例与Office文档。
// [OUTPUT]: 验证窗口切换和写入绑定。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// ---- Real-window binding fixture -------------------------------------------
// The fixture is a separate, signed AppKit app (scripts/window_fixture.swift)
// that owns three real titled windows: a target document, a second document
// and an optional same-titled duplicate. It is driven through a polling file
// protocol; key presses actually delivered to its window are counted there,
// so a refused action is proven undelivered rather than merely reported as
// refused.

const FIXTURE_CONTROL: &str = "/tmp/wali-window-fixture.control";
const FIXTURE_STATE: &str = "/tmp/wali-window-fixture.state";
const FIXTURE_TARGET_TITLE: &str = "WALI 目标文档";
const FIXTURE_OTHER_TITLE: &str = "WALI 另一份文档";

type FixtureState = std::collections::BTreeMap<String, String>;

fn fixture_state() -> Option<FixtureState> {
    let text = std::fs::read_to_string(FIXTURE_STATE).ok()?;
    Some(
        text.lines()
            .filter_map(|line| {
                line.split_once('=')
                    .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            })
            .collect(),
    )
}

fn fixture_wait(what: &str, timeout_ms: u64, check: impl Fn(&FixtureState) -> bool) -> Result<FixtureState, String> {
    let start = Instant::now();
    loop {
        if let Some(state) = fixture_state()
            && check(&state)
        {
            return Ok(state);
        }
        if start.elapsed().as_millis() as u64 > timeout_ms {
            return Err(format!(
                "窗口夹具未在 {timeout_ms}ms 内达到「{what}」：{:?}",
                fixture_state()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
}

fn fixture_keys(state: &FixtureState) -> u32 {
    state.get("keys").and_then(|v| v.parse().ok()).unwrap_or_default()
}

fn fixture_command(seq: &mut u64, command: &str) -> Result<(), String> {
    *seq += 1;
    std::fs::write(FIXTURE_CONTROL, format!("{} {command}\n", *seq)).map_err(|e| format!("无法写入窗口夹具指令：{e}"))
}

fn wait_focused_window(pid: i32, title: &str, copies: usize) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if let Ok(state) = controls::observe::focused_window(pid)
            && state.title == title
            && state.copies == copies
        {
            return Ok(());
        }
        if start.elapsed().as_millis() > 6000 {
            return Err(format!(
                "焦点窗口未在限时内变为「{title}」×{copies}：{:?}",
                controls::observe::focused_window(pid)
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
}

fn fixture_exit(pid: i32) {
    let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
    let _ = std::fs::remove_file(FIXTURE_CONTROL);
    let _ = std::fs::remove_file(FIXTURE_STATE);
}

fn window_binding_steps(pid: i32, bridge: &mut AgentBridge) -> Result<(), String> {
    use crate::harness::Tools;
    use serde_json::json;
    let cancel = Cancel::default();
    let scope = cancel.scoped();
    let mut seq = 0u64;
    // A read that returns Ok refreshes the window binding after a refusal.
    let relist = |bridge: &mut AgentBridge| -> Result<(), String> {
        bridge
            .call("list_windows", &json!({}), &scope)
            .map(|_| ())
            .map_err(|e| format!("读取窗口列表失败：{e}"))
    };
    // An inspection that establishes a ready snapshot. The first inspection
    // after a window change may return the "re-plan from this fresh look"
    // refusal while still storing the snapshot; the next action proceeds.
    let inspect = |bridge: &mut AgentBridge| -> Result<(), String> {
        match bridge.call("ui_inspect", &json!({}), &scope) {
            Ok(_) => Ok(()),
            Err(error) if error.contains("请根据最新窗口观察重新规划") || error.contains("请根据最新观察重新规划") => {
                Ok(())
            }
            Err(error) => Err(format!("窗口检查失败：{error}")),
        }
    };

    // 1. Bind to a unique target window through a successful read, then a
    //    ready observation, then the write itself.
    fixture_command(&mut seq, "focus main")?;
    fixture_wait("主窗口获得焦点", 6000, |s| {
        s.get("focus").map(String::as_str) == Some("main")
    })?;
    wait_focused_window(pid, FIXTURE_TARGET_TITLE, 1)?;
    relist(bridge)?;
    inspect(bridge)?;
    let binding = bridge.binding.clone().ok_or("成功观察后仍未建立目标窗口绑定")?;
    if binding.title != FIXTURE_TARGET_TITLE {
        return Err(format!("绑定标题不符：{}", binding.title));
    }
    let before = fixture_keys(&fixture_state().ok_or("夹具状态丢失")?);
    bridge
        .call(
            "key_press",
            &json!({"key": "space", "read_content": true, "expected_text": format!("WALI KEY {}", before + 1)}),
            &scope,
        )
        .map_err(|e| format!("绑定窗口内的按键应被允许：{e}"))?;
    fixture_wait("按键送达目标窗口", 3000, |s| fixture_keys(s) == before + 1)?;
    if bridge.pending {
        return Err("读回确认后动作仍停留在待核实状态".into());
    }
    println!(
        "window binding: 绑定目标窗口后，按键送达（keys {before} → {}）",
        before + 1
    );

    // 2. The user switches to another document: the write is refused before
    //    dispatch and the fixture window receives no key event at all.
    fixture_command(&mut seq, "focus other")?;
    fixture_wait("另一份文档获得焦点", 6000, |s| {
        s.get("focus").map(String::as_str) == Some("other")
    })?;
    wait_focused_window(pid, FIXTURE_OTHER_TITLE, 1)?;
    let before = fixture_keys(&fixture_state().ok_or("夹具状态丢失")?);
    let refusal = bridge
        .call("key_press", &json!({"key": "space"}), &scope)
        .expect_err("切换文档后的写入应被拒绝");
    if !refusal.starts_with("[WINDOW_CHANGED]") {
        return Err(format!("切换文档后的拒绝标记不符：{refusal}"));
    }
    if !refusal.contains(FIXTURE_OTHER_TITLE) {
        return Err(format!("拒绝信息未指出当前窗口：{refusal}"));
    }
    std::thread::sleep(std::time::Duration::from_millis(250));
    let after = fixture_keys(&fixture_state().ok_or("夹具状态丢失")?);
    if after != before {
        return Err(format!("被拒动作仍然派发了按键（keys {before} → {after}）"));
    }
    if !bridge.needs_rebind {
        return Err("窗口变化被拒后未进入待重新观察状态".into());
    }
    println!("window binding: 切换到另一份文档后写入被拒（[WINDOW_CHANGED]，未派发，keys 仍为 {before}）");

    // 3. A fresh window list clears the refusal and binds the new window;
    //    a fresh inspection readies the next action.
    relist(bridge)?;
    inspect(bridge)?;
    let rebound = bridge.binding.clone().ok_or("重新观察后未重新绑定窗口")?;
    if rebound.title != FIXTURE_OTHER_TITLE {
        return Err(format!("重新绑定标题不符：{}", rebound.title));
    }
    bridge
        .call(
            "key_press",
            &json!({"key": "space", "read_content": true, "expected_text": format!("WALI KEY {}", before + 1)}),
            &scope,
        )
        .map_err(|e| format!("重新观察后的按键应被允许：{e}"))?;
    fixture_wait("按键送达新窗口", 3000, |s| fixture_keys(s) == before + 1)?;
    if bridge.pending {
        return Err("读回确认后动作仍停留在待核实状态".into());
    }
    println!(
        "window binding: 重新观察后绑定到「{}」，写入恢复（keys {before} → {}）",
        rebound.title,
        before + 1
    );

    // 4. A same-titled duplicate window appears: neither window can be told
    //    apart, so the action is refused even though the title matches the
    //    last binding.
    fixture_command(&mut seq, "focus main")?;
    fixture_wait("主窗口重新获得焦点", 6000, |s| {
        s.get("focus").map(String::as_str) == Some("main")
    })?;
    wait_focused_window(pid, FIXTURE_TARGET_TITLE, 1)?;
    relist(bridge)?;
    inspect(bridge)?;
    fixture_command(&mut seq, "dup on")?;
    fixture_wait("同名窗口出现并获得焦点", 6000, |s| {
        s.get("focus").map(String::as_str) == Some("dup")
    })?;
    wait_focused_window(pid, FIXTURE_TARGET_TITLE, 2)?;
    let before = fixture_keys(&fixture_state().ok_or("夹具状态丢失")?);
    let refusal = bridge
        .call("key_press", &json!({"key": "space"}), &scope)
        .expect_err("同名窗口存在时的写入应被拒绝");
    if !refusal.starts_with("[WINDOW_AMBIGUOUS]") {
        return Err(format!("同名窗口的拒绝标记不符：{refusal}"));
    }
    std::thread::sleep(std::time::Duration::from_millis(250));
    let after = fixture_keys(&fixture_state().ok_or("夹具状态丢失")?);
    if after != before {
        return Err(format!("同名窗口下的被拒动作仍然派发了按键（keys {before} → {after}）"));
    }
    println!("window binding: 同名窗口出现后写入被拒（[WINDOW_AMBIGUOUS]，copies=2，未派发，keys 仍为 {before}）");

    // 5. Dismissing the duplicate and observing again re-establishes a unique
    //    target; the next write is delivered once.
    fixture_command(&mut seq, "dup off")?;
    fixture_wait("同名窗口关闭", 6000, |s| {
        s.get("focus").map(String::as_str) == Some("main") && s.get("windows").map(String::as_str) == Some("2")
    })?;
    wait_focused_window(pid, FIXTURE_TARGET_TITLE, 1)?;
    relist(bridge)?;
    inspect(bridge)?;
    let restored = bridge.binding.clone().ok_or("关闭同名窗口后未重新绑定")?;
    if restored.title != FIXTURE_TARGET_TITLE {
        return Err(format!("恢复后绑定标题不符：{}", restored.title));
    }
    bridge
        .call(
            "key_press",
            &json!({"key": "space", "read_content": true, "expected_text": format!("WALI KEY {}", before + 1)}),
            &scope,
        )
        .map_err(|e| format!("关闭同名窗口后的按键应被允许：{e}"))?;
    fixture_wait("按键送达恢复后的窗口", 3000, |s| {
        fixture_keys(s) == before + 1
    })?;
    if bridge.pending {
        return Err("读回确认后动作仍停留在待核实状态".into());
    }
    println!(
        "window binding: 关闭同名窗口并重新观察后恢复（keys {before} → {}）",
        before + 1
    );
    println!("窗口绑定验证通过：切换窗口拒绝且零派发 → 重新观察恢复 → 同名窗口拒绝且零派发 → 关闭后恢复");
    Ok(())
}

/// Integration check for target-window binding against real AppKit windows.
pub(crate) unsafe fn check_window_binding(fixture_app: &str) -> Result<(), String> {
    if !unsafe { controls::ax_ready() } {
        return Err("[BLOCKED_PERMISSION_AX] 需要辅助功能权限（请经应用本体启动）".into());
    }
    let fixture = std::path::Path::new(fixture_app);
    if !fixture.exists() {
        return Err(format!("找不到窗口夹具应用：{fixture_app}"));
    }
    // Stop a leftover fixture from an interrupted earlier run, if any.
    if let Some(state) = fixture_state()
        && let Some(pid) = state.get("pid").and_then(|v| v.parse::<i32>().ok())
    {
        fixture_exit(pid);
    }
    let _ = std::fs::remove_file(FIXTURE_CONTROL);
    let _ = std::fs::remove_file(FIXTURE_STATE);
    let launched = std::process::Command::new("/usr/bin/open")
        .arg("-n")
        .arg(fixture)
        .status()
        .map_err(|e| format!("无法启动窗口夹具：{e}"))?;
    if !launched.success() {
        return Err("窗口夹具启动失败".into());
    }
    let state = fixture_wait("夹具窗口就绪", 15000, |s| {
        s.get("ready").map(String::as_str) == Some("1")
    })?;
    let pid: i32 = state
        .get("pid")
        .and_then(|v| v.parse().ok())
        .ok_or("窗口夹具没有报告进程号")?;
    let mut bridge = observation_bridge(pid);
    let result = window_binding_steps(pid, &mut bridge);
    fixture_exit(pid);
    result
}

// Offline checks drive the real bridge with an empty UI queue. Stand in for
// the running app's main loop: confirmed actions are pre-approved
// (`App::notice` answers Notice::Confirm immediately), so an autonomous task
// can proceed without a human click.
pub(super) fn observation_bridge(pid: i32) -> AgentBridge {
    let cancel = Cancel::default();
    let (tx, rx) = UiSender::channel();
    std::thread::spawn(move || {
        while let Ok(event) = rx.recv() {
            if let Event::ScopedNotice(_, _, crate::task::Notice::Confirm(_, _, reply, _)) = event {
                let _ = reply.send(());
            }
        }
    });
    let task_id = cancel.task_id();
    AgentBridge {
        usage: Default::default(),
        revision: 0,
        pending: false,
        view: None,
        focus_watch: None,
        model_observation: None,
        open_presentation: false,
        has_model_turn: false,
        ever_action_ready: false,
        desktop_active: Default::default(),
        tx,
        id: 0,
        task_id,
        cancel: cancel.clone(),
        pid,
        screen: NSSize::new(1440., 900.),
        screen_lock_probe: || false,
        profile: Profile::preset(3),
        failures: Default::default(),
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
    }
}

// ---- Real Microsoft Excel document-switch check ----------------------------
// The synthetic fixture covers same-title ambiguity; this check adds the
// real Office path: two workbook windows of one Excel process, focus switched
// by opening the other workbook, a refused write, and a re-bound write path.

fn excel_pids() -> Vec<i32> {
    std::process::Command::new("/usr/bin/pgrep")
        .args(["-x", "Microsoft Excel"])
        .output()
        .ok()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .filter_map(|part| part.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

fn write_office_fixture(path: &std::path::Path, marker: &str) -> Result<(), String> {
    let mut book = rust_xlsxwriter::Workbook::new();
    let sheet = book.add_worksheet();
    sheet.write_string(0, 0, marker).map_err(|e| e.to_string())?;
    book.save(path).map_err(|e| e.to_string())
}

fn office_focus(pid: i32, title: &str) -> Result<(), String> {
    let start = Instant::now();
    loop {
        if let Ok(state) = controls::observe::focused_window(pid)
            && state.title == title
            && state.copies == 1
        {
            return Ok(());
        }
        if start.elapsed().as_millis() > 15000 {
            return Err(format!(
                "Excel 焦点窗口未在限时内变为「{title}」：{:?}",
                controls::observe::focused_window(pid)
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

/// Integration check against real Microsoft Excel workbook windows.
pub(crate) unsafe fn check_office_window_binding() -> Result<(), String> {
    use crate::harness::Tools;
    use serde_json::json;
    if !unsafe { controls::ax_ready() } {
        return Err("[BLOCKED_PERMISSION_AX] 需要辅助功能权限（请经应用本体启动）".into());
    }
    let root = navigation::test_dir().join("office-window-binding");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).map_err(|e| format!("无法创建 Excel 夹具目录：{e}"))?;
    let first = root.join("明细.xlsx");
    let second = root.join("另一份.xlsx");
    write_office_fixture(&first, "WALI OFFICE 明细")?;
    write_office_fixture(&second, "WALI OFFICE 另一份")?;

    let before = excel_pids();
    let started_excel = before.is_empty();
    let open = |path: &std::path::Path| -> Result<(), String> {
        let status = std::process::Command::new("/usr/bin/open")
            .args(["-a", "Microsoft Excel"])
            .arg(path)
            .status()
            .map_err(|e| format!("无法启动 Microsoft Excel：{e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("Microsoft Excel 启动失败".into())
        }
    };
    open(&first)?;
    let start = Instant::now();
    let pid = loop {
        if let Some(pid) = excel_pids().into_iter().find(|pid| !before.contains(pid)) {
            break pid;
        }
        if start.elapsed().as_millis() > 12000 {
            return Err("Microsoft Excel 进程未出现".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let result = (|| -> Result<(), String> {
        let cancel = Cancel::default();
        let scope = cancel.scoped();
        office_focus(pid, "明细")?;
        let mut bridge = observation_bridge(pid);
        bridge
            .call("list_windows", &json!({}), &scope)
            .map_err(|e| format!("读取 Excel 窗口列表失败：{e}"))?;
        let bound = bridge.binding.clone().ok_or("观察 Excel 后未建立窗口绑定")?;
        if bound.title != "明细" || bound.app != "Microsoft Excel" {
            return Err(format!("Excel 绑定不符：{}「{}」", bound.app, bound.title));
        }
        println!("office window binding: 已绑定真实 Excel 工作簿「{}」", bound.title);

        // Opening the other workbook switches Excel's focused window.
        open(&second)?;
        office_focus(pid, "另一份")?;
        let refusal = bridge
            .call("key_press", &json!({"key": "escape"}), &scope)
            .expect_err("Excel 切换工作簿后的写入应被拒绝");
        if !refusal.starts_with("[WINDOW_CHANGED]") || !refusal.contains("另一份") {
            return Err(format!("Excel 切换工作簿后的拒绝不符：{refusal}"));
        }
        if bridge.last_call_dispatched {
            return Err("被拒动作仍标记为已派发".into());
        }
        println!("office window binding: 切换到另一工作簿后写入被拒（[WINDOW_CHANGED]，未派发）");

        // A fresh window list binds the new workbook window.
        bridge
            .call("list_windows", &json!({}), &scope)
            .map_err(|e| format!("重新读取 Excel 窗口列表失败：{e}"))?;
        let rebound = bridge.binding.clone().ok_or("重新观察后未重新绑定 Excel 窗口")?;
        if rebound.title != "另一份" {
            return Err(format!("Excel 重新绑定标题不符：{}", rebound.title));
        }
        println!("office window binding: 重新观察后绑定到「另一份」");

        // Reopening the first workbook brings its window back to the front.
        open(&first)?;
        office_focus(pid, "明细")?;
        bridge
            .call("list_windows", &json!({}), &scope)
            .map_err(|e| format!("再次读取 Excel 窗口列表失败：{e}"))?;
        let restored = bridge.binding.clone().ok_or("切回首个工作簿后未重新绑定")?;
        if restored.title != "明细" {
            return Err(format!("Excel 切回后绑定标题不符：{}", restored.title));
        }
        println!(
            "office window binding: 切回首个工作簿并重新观察后恢复绑定
Office 窗口绑定验证通过：真实 Excel 双工作簿切换被拒 → 重新观察重绑 → 切回恢复"
        );
        Ok(())
    })();
    if started_excel {
        let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
    }
    let _ = std::fs::remove_dir_all(&root);
    result
}
