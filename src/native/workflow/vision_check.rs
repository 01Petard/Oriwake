// [INPUT]: 多窗口视觉样例。
// [OUTPUT]: 验证目标移动和遮挡后的点击。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// ---- General visual target check -------------------------------------------
// Three real AppKit windows: standard AX button, custom-drawn canvas (OCR
// only) and a dynamic target that moves or is covered by another window.
// Screenshots are taken with the system tool and recognized locally; clicks
// are refused unless they fall inside the target located in the current
// observation.

pub(super) const VISION_CONTROL: &str = "/tmp/wali-vision-fixture.control";
pub(super) const VISION_STATE: &str = "/tmp/wali-vision-fixture.state";

pub(super) fn vision_state() -> Option<std::collections::BTreeMap<String, String>> {
    let text = std::fs::read_to_string(VISION_STATE).ok()?;
    Some(
        text.lines()
            .filter_map(|line| {
                line.split_once('=')
                    .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
            })
            .collect(),
    )
}

pub(super) fn vision_number(state: &std::collections::BTreeMap<String, String>, key: &str) -> f64 {
    state.get(key).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.)
}

pub(super) fn vision_wait(
    what: &str,
    timeout_ms: u64,
    check: impl Fn(&std::collections::BTreeMap<String, String>) -> bool,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let start = Instant::now();
    loop {
        if let Some(state) = vision_state()
            && check(&state)
        {
            return Ok(state);
        }
        if start.elapsed().as_millis() as u64 > timeout_ms {
            return Err(format!(
                "视觉夹具未在 {timeout_ms}ms 内达到「{what}」：{:?}",
                vision_state()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
}

pub(super) fn vision_command(seq: &mut u64, command: &str) -> Result<(), String> {
    *seq += 1;
    std::fs::write(VISION_CONTROL, format!("{} {command}\n", *seq)).map_err(|e| format!("无法写入视觉夹具指令：{e}"))
}

fn vision_window_frame(state: &std::collections::BTreeMap<String, String>) -> crate::desktop::vision_targets::Rect {
    crate::desktop::vision_targets::Rect::new(
        vision_number(state, "window_x"),
        vision_number(state, "window_y"),
        vision_number(state, "window_w"),
        vision_number(state, "window_h"),
    )
}

pub(super) unsafe fn vision_click(point: (f64, f64)) -> Result<(), String> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightPostEventAccess() -> bool;
        fn CGEventCreateMouseEvent(source: Obj, kind: u32, point: NSPoint, button: u32) -> Obj;
        fn CGEventSetIntegerValueField(event: Obj, field: u32, value: i64);
        fn CGEventPost(tap: u32, event: Obj);
        fn CFRelease(obj: Obj);
    }
    if !unsafe { CGPreflightPostEventAccess() } {
        return Err("[BLOCKED_PERMISSION_AX] 需要辅助功能权限才能派发点击（请经应用本体启动）".into());
    }
    // Both the fixture state and Quartz mouse events use global top-left
    // display coordinates, so the point is posted unchanged.
    let at = NSPoint::new(point.0, point.1);
    for kind in [5u32, 1, 2] {
        let event = unsafe { CGEventCreateMouseEvent(NIL, kind, at, 0) };
        if event.is_null() {
            return Err("无法生成鼠标事件".into());
        }
        if kind != 5 {
            unsafe { CGEventSetIntegerValueField(event, 1, 1) };
        }
        unsafe {
            CGEventPost(1, event);
            CFRelease(event);
        }
        std::thread::sleep(std::time::Duration::from_millis(35));
    }
    Ok(())
}

pub(super) unsafe fn vision_capture(
    tag: &str,
    display: u32,
) -> Result<Vec<crate::desktop::vision_targets::OcrRegion>, String> {
    let path = std::env::temp_dir().join(format!("wali-vision-{}-{tag}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let path_text = path.to_string_lossy().into_owned();
    let mut command = std::process::Command::new("/usr/sbin/screencapture");
    command.arg("-x");
    if display > 1 {
        command.args(["-D", &display.to_string()]);
    }
    let status = command
        .arg(&path_text)
        .status()
        .map_err(|e| format!("无法调用系统截图：{e}"))?;
    if !status.success() {
        return Err("系统截图失败".into());
    }
    let zones = unsafe { video::ocr_image_file(&path.to_string_lossy()) }.map_err(|e| format!("本地识别失败：{e}"))?;
    let _ = std::fs::remove_file(&path);
    Ok(zones
        .into_iter()
        .map(|zone| crate::desktop::vision_targets::OcrRegion {
            text: zone.text,
            normalized: crate::desktop::vision_targets::Rect::new(
                zone.rect.origin.x,
                zone.rect.origin.y,
                zone.rect.size.width,
                zone.rect.size.height,
            ),
            confidence: 1.,
        })
        .collect())
}

pub(super) unsafe fn vision_screens() -> crate::desktop::vision_targets::Screens {
    use crate::desktop::vision_targets::{Display, Rect, Screens};
    let main_height = screen_frame().size.height;
    let list: Obj = msg_send![class!(NSScreen), screens];
    let count: usize = if list.is_null() { 0 } else { msg_send![list, count] };
    let mut displays = Vec::new();
    for index in 0..count {
        let screen: Obj = msg_send![list, objectAtIndex: index];
        let frame: NSRect = msg_send![screen, frame];
        displays.push(Display {
            id: index as u32 + 1,
            frame: Rect::new(
                frame.origin.x,
                main_height - (frame.origin.y + frame.size.height),
                frame.size.width,
                frame.size.height,
            ),
            scale: 1.,
        });
    }
    if displays.is_empty() {
        let screen = screen_frame().size;
        return Screens::main_only(screen.width, screen.height);
    }
    Screens { displays }
}

pub(in crate::native) unsafe fn check_vision_targets(fixture_app: &str, mode: &str) {
    use crate::desktop::vision_targets::{Relocation, Tracker};
    let fixture_dir = std::path::Path::new(fixture_app);
    let binary = fixture_dir.join("Contents/MacOS/WaliVisionFixture");
    let binary = if binary.exists() {
        binary
    } else {
        fixture_dir.to_path_buf()
    };
    if !binary.exists() {
        eprintln!("找不到视觉夹具：{}", binary.display());
        std::process::exit(1);
    }
    if let Some(state) = vision_state()
        && let Some(pid) = state.get("pid").and_then(|v| v.parse::<i32>().ok())
    {
        let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
    }
    let _ = std::fs::remove_file(VISION_CONTROL);
    let _ = std::fs::remove_file(VISION_STATE);
    let child = std::process::Command::new(&binary)
        .arg(mode)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动视觉夹具：{e}"))
        .unwrap();
    let finish = |pid: i32, mut seq: u64| {
        let _ = vision_command(&mut seq, "quit");
        std::thread::sleep(std::time::Duration::from_millis(150));
        let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
        let _ = std::fs::remove_file(VISION_CONTROL);
        let _ = std::fs::remove_file(VISION_STATE);
    };
    let result: Result<(), String> = (|| {
        let state = vision_wait("视觉夹具就绪", 15000, |s| {
            s.get("ready").map(String::as_str) == Some("1") && s.get("mode").map(String::as_str) == Some(mode)
        })?;
        let pid: i32 = state
            .get("pid")
            .and_then(|v| v.parse().ok())
            .ok_or("视觉夹具没有报告进程号")?;
        let _ = std::process::Command::new("/bin/sleep").arg("0.35").status();
        let mut seq = 0u64;
        let label = match mode {
            "standard" => "确认视觉目标",
            "canvas" => "画布目标",
            "dynamic" => "移动目标",
            other => return Err(format!("未知视觉夹具模式：{other}")),
        };
        if mode == "standard" {
            let mut bridge = observation_bridge(pid);
            let cancel = bridge.cancel.clone();
            let scope = cancel.scoped();
            let inspect = |bridge: &mut AgentBridge| match bridge.call("ui_inspect", &json!({}), &scope) {
                Ok(_) => Ok(()),
                Err(error)
                    if error.contains("请根据最新窗口观察重新规划") || error.contains("请根据最新观察重新规划") =>
                {
                    Ok(())
                }
                Err(error) => Err(format!("观察视觉夹具失败：{error}")),
            };
            inspect(&mut bridge)?;
            let found = bridge
                .call("ui_find", &json!({"label": label}), &scope)
                .map_err(|e| format!("标准控件定位失败：{e}"))?;
            if !found.contains(label) {
                return Err(format!("标准控件定位未返回目标名称：{found}"));
            }
            let clicked = bridge
                .call("ui_click", &json!({"label": label}), &scope)
                .map_err(|e| format!("标准控件点击失败：{e}"))?;
            drop(clicked);
            let after = vision_wait("标准按钮点击计数", 3000, |s| {
                s.get("hits").and_then(|v| v.parse::<u32>().ok()) == Some(1)
            })?;
            let _ = inspect(&mut bridge);
            println!(
                "通用视觉: 标准控件 → UI 查找并点击「{label}」，夹具计数 {} → 1",
                state.get("hits").cloned().unwrap_or_default()
            );
            println!(
                "标准控件目标验证通过（命中 {}，未命中 {}）",
                after.get("hits").cloned().unwrap_or_default(),
                after.get("misses").cloned().unwrap_or_default()
            );
            return Ok(());
        }
        // Custom-drawn modes: locate from a fresh screenshot + local OCR.
        let screens = vision_screens();
        let display_id = |state: &std::collections::BTreeMap<String, String>| -> u32 {
            state.get("display").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1)
        };
        let title = state.get("title").cloned().unwrap_or_default();
        let window = vision_window_frame(&state);
        let mut tracker = Tracker::new(&title);
        let regions = vision_capture(mode, display_id(&state))?;
        let target = tracker
            .locate(label, &screens, display_id(&state), &title, window, &regions)
            .map_err(|relocation| format!("首次定位失败：{}", relocation.label()))?
            .clone();
        if target.source != crate::desktop::vision_targets::VisionSource::Ocr {
            return Err("自绘目标应由 OCR 路径定位".into());
        }
        vision_click(target.frame.center())?;
        let after = vision_wait("自绘目标点击计数", 3000, |s| {
            s.get("hits").and_then(|v| v.parse::<u32>().ok()) == Some(1)
        })?;
        if after.get("misses").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0) != 0 {
            return Err("首次点击落在目标范围外".into());
        }
        println!(
            "通用视觉: 自绘画布 → 本地 OCR 定位「{label}」并点击，夹具计数 0 → 1（范围 {:.0},{:.0} {:.0}×{:.0}）",
            target.frame.x, target.frame.y, target.frame.width, target.frame.height
        );

        // Occlusion: another window covers the target; the screenshot no
        // longer shows the label and a click at the old coordinate is refused
        // without touching the fixture.
        let before_occlude = after.get("hits").cloned().unwrap_or_default();
        vision_command(&mut seq, "occlude on")?;
        vision_wait("目标被遮挡", 3000, |s| {
            s.get("occluded").map(String::as_str) == Some("1")
        })?;
        std::thread::sleep(std::time::Duration::from_millis(180));
        let covered = vision_capture("occluded", 1)?;
        let hidden = tracker.locate(label, &screens, 1, &title, window, &covered);
        if !matches!(hidden, Err(Relocation::Occluded) | Err(Relocation::Missing)) {
            return Err(format!("遮挡后仍定位到目标：{hidden:?}"));
        }
        if tracker.click_point(target.frame.center()).is_ok() {
            return Err("遮挡后旧坐标仍可点击".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
        let still = vision_state().ok_or("夹具状态丢失")?;
        if still.get("hits").cloned().unwrap_or_default() != before_occlude {
            return Err("遮挡状态下的被拒点击仍改变了夹具计数".into());
        }
        vision_command(&mut seq, "occlude off")?;
        vision_wait("遮挡解除", 3000, |s| {
            s.get("occluded").map(String::as_str) == Some("0")
        })?;
        std::thread::sleep(std::time::Duration::from_millis(180));
        let visible = vision_capture("unoccluded", 1)?;
        let located = tracker
            .locate(label, &screens, 1, &title, window, &visible)
            .map_err(|relocation| format!("遮挡解除后重新定位失败：{}", relocation.label()))?
            .clone();
        vision_click(located.frame.center())?;
        vision_wait("遮挡解除后点击计数", 3000, |s| {
            s.get("hits").and_then(|v| v.parse::<u32>().ok()) == Some(2)
        })?;
        println!(
            "通用视觉: 遮挡窗口盖住目标 → 识别不到且旧坐标被拒（命中保持 {}）→ 移开遮挡后重新定位并点击（命中 2）",
            before_occlude
        );
        if mode == "canvas" {
            println!("通用视觉与目标重定位验证通过：标准控件 / 自绘画布 → 定位、操作、读回一致");
            return Ok(());
        }
        // Dynamic: move the target; the old coordinate is refused and a new
        // screenshot re-locates the moved target before clicking.
        let old_center = located.frame.center();
        let before_move = vision_state().ok_or("夹具状态丢失")?;
        let old_target_x = vision_number(&before_move, "target_x");
        vision_command(&mut seq, "move right")?;
        vision_wait("目标移动", 3000, |s| {
            vision_number(s, "target_x") > old_target_x + 20.
        })?;
        std::thread::sleep(std::time::Duration::from_millis(180));
        let moved_regions = vision_capture("moved", 1)?;
        let moved = tracker
            .locate(label, &screens, 1, &title, window, &moved_regions)
            .map_err(|relocation| format!("目标移动后重新定位失败：{}", relocation.label()))?
            .clone();
        if !matches!(tracker.last_relocation(), Some(Relocation::Moved { .. })) {
            return Err("目标移动后未标记为已移动".into());
        }
        if tracker.click_point(old_center).is_ok() {
            return Err("目标移动后旧坐标未被拒绝".into());
        }
        if vision_click(moved.frame.center()).is_err() {
            return Err("新位置点击失败".into());
        }
        let third = vision_wait("移动后点击计数", 3000, |s| {
            s.get("hits").and_then(|v| v.parse::<u32>().ok()) == Some(3)
        })?;
        println!(
            "通用视觉: 动态目标移动 → 旧坐标被拒，重新定位后点击（命中 3，目标范围 x {:.0}→{:.0}）",
            located.frame.x, moved.frame.x
        );
        // The whole window shifts: its geometry must be re-read and the
        // target re-located in the new frame.
        let before_window = vision_state().ok_or("夹具状态丢失")?;
        let old_window_x = vision_number(&before_window, "window_x");
        let old_center = moved.frame.center();
        vision_command(&mut seq, "window move")?;
        let shifted = vision_wait("窗口移动", 3000, |s| {
            vision_number(s, "window_x") > old_window_x + 20.
        })?;
        let new_window = vision_window_frame(&shifted);
        tracker.window_changed(&title, new_window);
        if tracker.click_point(old_center).is_ok() {
            return Err("窗口移动后旧坐标未被拒绝".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(180));
        let shifted_regions = vision_capture("shifted", 1)?;
        let relocated = tracker
            .locate(label, &screens, 1, &title, new_window, &shifted_regions)
            .map_err(|relocation| format!("窗口移动后重新定位失败：{}", relocation.label()))?
            .clone();
        vision_click(relocated.frame.center())?;
        let mut last = vision_wait("窗口移动后点击计数", 3000, |s| {
            s.get("hits").and_then(|v| v.parse::<u32>().ok()) == Some(4)
        })?;
        println!(
            "通用视觉: 窗口整体移动 → 旧窗口坐标被拒，新窗口内重新定位并点击（命中 4，窗口 x {:.0}→{:.0}）",
            old_window_x, new_window.x
        );
        // Second display: move the window to the other screen, re-read its
        // geometry and locate the target in that display's own screenshot.
        if screens.displays.len() > 1 {
            let before_display = vision_state().ok_or("夹具状态丢失")?;
            let old_center = relocated.frame.center();
            vision_command(&mut seq, "display 2")?;
            let moved_display = vision_wait("窗口移动到副屏", 3000, |s| {
                s.get("display").map(String::as_str) == Some("2")
            })?;
            let display_id = display_id(&moved_display);
            let new_window = vision_window_frame(&moved_display);
            tracker.window_changed(&title, new_window);
            if tracker.click_point(old_center).is_ok() {
                return Err("窗口移到副屏后旧屏坐标未被拒绝".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
            let other_regions = vision_capture("display2", display_id)?;
            let other = tracker
                .locate(label, &screens, display_id, &title, new_window, &other_regions)
                .map_err(|relocation| format!("副屏重新定位失败：{}", relocation.label()))?
                .clone();
            if other.display != display_id {
                return Err("副屏目标显示编号不符".into());
            }
            vision_click(other.frame.center())?;
            let fifth = vision_wait("副屏点击计数", 3000, |s| {
                s.get("hits").and_then(|v| v.parse::<u32>().ok()) == Some(5)
            })?;
            println!(
                "通用视觉: 窗口移到副屏（display {}）→ 主屏旧坐标被拒，副屏截图重新定位并点击（命中 5，窗口 x {:.0}→{:.0}）",
                display_id,
                vision_number(&before_display, "window_x"),
                new_window.x
            );
            last = fifth;
        }
        println!(
            "动态目标验证通过（命中 {}，未命中 {}）",
            last.get("hits").cloned().unwrap_or_default(),
            last.get("misses").cloned().unwrap_or_default()
        );
        let _ = third;
        Ok(())
    })();
    let state_pid = vision_state()
        .and_then(|s| s.get("pid").and_then(|v| v.parse::<i32>().ok()))
        .unwrap_or(child.id() as i32);
    finish(state_pid, 0);
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
