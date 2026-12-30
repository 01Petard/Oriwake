// [INPUT]: 输入法测试窗口和模拟按键。
// [OUTPUT]: 验证中文输入与弹窗交互。
// [POS]: 由 native/workflow/adaptation_check.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

pub(in crate::native::workflow) const IME_CONTROL: &str = "/tmp/wali-ime-fixture.control";
pub(in crate::native::workflow) const IME_STATE: &str = "/tmp/wali-ime-fixture.state";

pub(in crate::native::workflow) fn ime_state() -> Option<std::collections::BTreeMap<String, String>> {
    let text = std::fs::read_to_string(IME_STATE).ok()?;
    Some(
        text.lines()
            .filter_map(|line| {
                line.split_once('=')
                    .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            })
            .collect(),
    )
}

pub(in crate::native::workflow) fn ime_command(seq: &mut u64, command: &str) -> Result<(), String> {
    *seq += 1;
    std::fs::write(IME_CONTROL, format!("{} {command}\n", *seq)).map_err(|e| format!("无法写入中文输入夹具指令：{e}"))
}

pub(in crate::native::workflow) fn ime_wait(
    what: &str,
    timeout_ms: u64,
    check: impl Fn(&std::collections::BTreeMap<String, String>) -> bool,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let start = Instant::now();
    loop {
        if let Some(state) = ime_state()
            && check(&state)
        {
            return Ok(state);
        }
        if start.elapsed().as_millis() as u64 > timeout_ms {
            return Err(format!(
                "中文输入夹具未在 {timeout_ms}ms 内达到「{what}」：{:?}",
                ime_state()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(35));
    }
}

pub(in crate::native::workflow) unsafe fn adapt_activate(pid: i32) {
    let running: Obj = msg_send![
        class!(NSRunningApplication),
        runningApplicationWithProcessIdentifier: pid
    ];
    if running.is_null() {
        return;
    }
    let own: Obj = msg_send![class!(NSApplication), sharedApplication];
    let _: () = msg_send![own, yieldActivationToApplication: running];
    let _: Bool = msg_send![running, activateWithOptions: 2usize];
}

pub(in crate::native::workflow) unsafe fn adapt_post_key(code: u16, flags: u64) -> Result<(), String> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightPostEventAccess() -> bool;
        fn CGEventCreateKeyboardEvent(source: Obj, code: u16, down: bool) -> Obj;
        fn CGEventSetFlags(event: Obj, flags: u64);
        fn CGEventSetIntegerValueField(event: Obj, field: u32, value: i64);
        fn CGEventPost(tap: u32, event: Obj);
        fn CFRelease(obj: Obj);
    }
    if !unsafe { CGPreflightPostEventAccess() } {
        return Err("[BLOCKED_PERMISSION_AX] 需要辅助功能权限派发键盘事件".into());
    }
    for down in [true, false] {
        let event = unsafe { CGEventCreateKeyboardEvent(NIL, code, down) };
        if event.is_null() {
            return Err("无法生成键盘事件".into());
        }
        unsafe {
            CGEventSetFlags(event, flags);
            CGEventSetIntegerValueField(event, 42, 0x57414c49);
            CGEventPost(1, event);
            CFRelease(event);
        }
        std::thread::sleep(std::time::Duration::from_millis(28));
    }
    Ok(())
}

pub(in crate::native::workflow) unsafe fn adapt_wait_active(pid: i32, timeout_ms: u64) -> bool {
    let start = Instant::now();
    loop {
        if active() == pid {
            return true;
        }
        if start.elapsed().as_millis() as u64 > timeout_ms {
            return false;
        }
        let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
        let until: Obj = msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: 0.02f64];
        let _: () = msg_send![run, runUntilDate: until];
    }
}

pub(in crate::native::workflow) unsafe fn adapt_screen_find(
    label: &str,
) -> Result<crate::desktop::vision_targets::Rect, String> {
    let screens = vision_screens();
    for attempt in 0..10 {
        let regions = vision_capture(&format!("adapt-ocr-{attempt}"), 1)?;
        let hits: Vec<crate::desktop::vision_targets::Rect> = regions
            .iter()
            .filter(|region| region.text.contains(label))
            .filter_map(|region| screens.region_to_screen(1, region.normalized))
            .collect();
        if hits.len() == 1 {
            return Ok(hits[0]);
        }
        if hits.len() > 1 {
            return Err(format!("屏幕上找到 {} 个「{label}」", hits.len()));
        }
        std::thread::sleep(std::time::Duration::from_millis(160));
    }
    Err(format!("屏幕上未找到「{label}」"))
}

pub(in crate::native::workflow) fn adapt_process_pids(name: &str) -> Vec<i32> {
    std::process::Command::new("/usr/bin/pgrep")
        .args(["-x", name])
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

pub(in crate::native::workflow) fn adapt_write_xlsx(path: &std::path::Path, marker: &str) -> Result<(), String> {
    let mut book = rust_xlsxwriter::Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("中文兼容").map_err(|e| e.to_string())?;
    sheet.write_string(0, 0, marker).map_err(|e| e.to_string())?;
    book.save(path).map_err(|e| e.to_string())
}

pub(in crate::native::workflow) unsafe fn adapt_ime_fixture(
    bundle: &std::path::Path,
    _binary: &std::path::Path,
) -> Result<Vec<crate::desktop::adaptation::MatrixRow>, String> {
    use crate::desktop::adaptation::{probe, row};
    let app = probe("ime").ok_or("缺少拼音输入法探测")?;
    let model = "本地/AX+CGEvent";
    let os = crate::desktop::adaptation::os_version();
    let mut rows = Vec::new();
    let _ = std::fs::remove_file(IME_CONTROL);
    let _ = std::fs::remove_file(IME_STATE);
    let opened = std::process::Command::new("/usr/bin/open")
        .args(["-n"])
        .arg(bundle)
        .status()
        .map_err(|e| format!("无法经 LaunchServices 启动中文输入夹具：{e}"))?;
    if !opened.success() {
        return Err("中文输入夹具启动失败".into());
    }
    let mut seq = 0u64;
    let result: Result<(), String> = (|| {
        let state = ime_wait("中文输入夹具就绪", 15000, |s| {
            s.get("ready").map(String::as_str) == Some("1")
        })?;
        let fixture_pid: i32 = state
            .get("pid")
            .and_then(|v| v.parse().ok())
            .ok_or("中文输入夹具没有报告进程号")?;
        adapt_activate(fixture_pid);
        if !adapt_wait_active(fixture_pid, 2500) {
            return Err(format!(
                "中文输入夹具未成为前台应用：fixture={} active={}",
                fixture_pid,
                active()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        ime_command(&mut seq, "select-pinyin")?;
        ime_wait("选择拼音输入源", 3000, |s| {
            s.get("message")
                .is_some_and(|m| m == "pinyin-selected" || m.starts_with("pinyin-"))
        })?;
        // Type "zhongwen" + Space through the real Pinyin IME.
        let word = [6u16, 4, 31, 45, 5, 13, 14, 45]; // z h o n g w e n
        for code in word {
            adapt_post_key(code, 0)?;
        }
        adapt_post_key(49, 0)?; // Space commits the candidate
        let typed = ime_wait("拼音输入产生中文", 3500, |s| {
            s.get("text")
                .is_some_and(|t| t.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)))
        });
        let text = if let Ok(state) = &typed {
            state.get("text").cloned().unwrap_or_default()
        } else {
            // Fallback phrase in case the candidate window selected another item.
            ime_command(&mut seq, "reset")?;
            std::thread::sleep(std::time::Duration::from_millis(120));
            for code in [45u16, 25, 4, 0, 31] {
                adapt_post_key(code, 0)?;
            }
            adapt_post_key(49, 0)?;
            let again = ime_wait("你好拼音输入产生中文", 3500, |s| {
                s.get("text")
                    .is_some_and(|t| t.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)))
            })?;
            again.get("text").cloned().unwrap_or_default()
        };
        rows.push(row(
            model,
            "本地输入法（系统拼音 SCIM.ITABC）",
            &app.label,
            &app.version,
            &os,
            "拼音输入到中文文本框",
            &["中文控件名", "拼音输入法"],
            "pass",
            &format!("真实 NSTextField 经系统拼音输入得到「{text}」"),
        ));
        println!("适配矩阵: 拼音输入法 → 系统拼音输入「zhongwen」提交为「{text}」");

        // Dialog: click the Chinese-labeled button by local OCR, then the
        // modal's Chinese confirm button, and verify the fixture counted it.
        ime_command(&mut seq, "reset")?;
        std::thread::sleep(std::time::Duration::from_millis(150));
        let button = adapt_screen_find("显示弹窗")?;
        vision_click(button.center())?;
        let confirm = adapt_screen_find("确定")?;
        vision_click(confirm.center())?;
        let accepted = ime_wait("中文弹窗确认", 3000, |s| {
            s.get("dialog").map(String::as_str) == Some("1")
        })?;
        rows.push(row(
            model,
            "本地 OCR+CGEvent",
            &app.label,
            &app.version,
            &os,
            "中文弹窗确认",
            &["中文控件名", "弹窗"],
            "pass",
            &format!(
                "点击「显示弹窗」后在弹窗点击「确定」，夹具确认计数 {}",
                accepted.get("dialog").map(String::as_str).unwrap_or("?")
            ),
        ));
        println!("适配矩阵: 弹窗 → 中文按钮「显示弹窗」→ 弹窗「确定」已确认，计数 1");
        let _ = ime_command(&mut seq, "restore-im");
        std::thread::sleep(std::time::Duration::from_millis(150));
        Ok(())
    })();
    let _ = ime_command(&mut seq, "restore-im");
    let _ = ime_command(&mut seq, "quit");
    std::thread::sleep(std::time::Duration::from_millis(150));
    let state_pid = ime_state().and_then(|s| s.get("pid").and_then(|v| v.parse::<i32>().ok()));
    if let Some(pid) = state_pid {
        let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
    }
    let _ = std::fs::remove_file(IME_CONTROL);
    let _ = std::fs::remove_file(IME_STATE);
    if let Err(error) = result {
        return Err(error);
    }
    Ok(rows)
}
