// [INPUT]: 计算器控件与表达式。
// [OUTPUT]: 输入表达式并核验主显示结果。
// [POS]: 由 native/controls/pilot.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// Calculator's history is a separate AX scroll area. Read only the actual
// editor, whose static text is the expression or result currently displayed.
unsafe fn calculator_editor(window: &Owned, cancel: &Cancel) -> Result<Owned, String> {
    let mut queue = std::collections::VecDeque::from([Owned(CFRetain(window.0))]);
    let start = Instant::now();
    let mut found = None;
    let mut visited = 0;
    while let Some(node) = queue.pop_front() {
        cancel.check()?;
        if visited >= 120 || start.elapsed() > Duration::from_millis(350) {
            return Err("无法完整核实计算器主显示区".into());
        }
        visited += 1;
        let role = string(node.0, "AXRole");
        if role == "AXScrollArea" {
            let name = string(node.0, "AXDescription");
            if matches!(
                name.to_ascii_lowercase().as_str(),
                "输入" | "编辑字段" | "edit field" | "entry field"
            ) {
                if found.is_some() {
                    return Err("计算器存在多个编辑显示区".into());
                }
                found = Some(node);
            }
            // Never use a history row as evidence of the main result.
            continue;
        }
        if matches!(
            role.as_str(),
            "AXButton" | "AXStaticText" | "AXRow" | "AXCell" | "AXOutline" | "AXCheckBox"
        ) {
            continue;
        }
        if let Some(children) = attr(node.0, "AXChildren")
            && CFGetTypeID(children.0) == CFArrayGetTypeID()
        {
            let count: usize = msg_send![children.0, count];
            if count > 120usize.saturating_sub(visited + queue.len()) {
                return Err("无法完整核实计算器主显示区".into());
            }
            for i in 0..count {
                let child: Obj = msg_send![children.0,objectAtIndex:i];
                if !child.is_null() {
                    queue.push_back(Owned(CFRetain(child)));
                }
            }
        }
    }
    found.ok_or("没有找到计算器可核验的主显示区".into())
}
unsafe fn calculator_value(editor: &Owned, cancel: &Cancel) -> Result<String, String> {
    let mut queue = std::collections::VecDeque::from([Owned(CFRetain(editor.0))]);
    let mut value = None;
    let mut visited = 0;
    while let Some(node) = queue.pop_front() {
        cancel.check()?;
        visited += 1;
        if visited > 24 {
            return Err("计算器显示区内容无法核实".into());
        }
        if string(node.0, "AXRole") == "AXStaticText" {
            if let Some(text) = string_value(node.0, "AXValue").filter(|text| !text.trim().is_empty()) {
                if value.is_some() {
                    return Err("计算器显示区出现多个显示值".into());
                }
                value = Some(crate::services::calculator::normalized_display(&text));
            }
            continue;
        }
        if let Some(children) = attr(node.0, "AXChildren")
            && CFGetTypeID(children.0) == CFArrayGetTypeID()
        {
            let count: usize = msg_send![children.0, count];
            if count > 24usize.saturating_sub(visited + queue.len()) {
                return Err("计算器显示区内容无法核实".into());
            }
            for i in 0..count {
                let child: Obj = msg_send![children.0,objectAtIndex:i];
                if !child.is_null() {
                    queue.push_back(Owned(CFRetain(child)));
                }
            }
        }
    }
    value.ok_or("计算器主显示区暂时没有文字".into())
}
fn calculator_key(c: char) -> Option<(u16, u64)> {
    Some(match c {
        '*' => (67, 0),
        '/' => (75, 0),
        '+' => (69, 0),
        '-' => (78, 0),
        '.' => (65, 0),
        '(' => (25, 1 << 17),
        ')' => (29, 1 << 17),
        digit if digit.is_ascii_digit() => chord(&digit.to_string())?,
        _ => return None,
    })
}
pub(in crate::native) fn calculate(
    pid: i32,
    size: NSSize,
    expression: &str,
    expected_previous: Option<&str>,
    cancel: &Cancel,
    lease: ActionLease,
    mut notify: impl FnMut(Notice),
) -> Result<String, String> {
    let expression = crate::services::calculator::expression(expression)?;
    let keys = expression
        .chars()
        .map(calculator_key)
        .collect::<Option<Vec<_>>>()
        .ok_or("算式有不支持的按键")?;
    let timing = crate::diagnostics::performance::Span::new("calculator_input");
    objc2::rc::autoreleasepool(|_| unsafe {
        cancel.check()?;
        let running: Obj = msg_send![class!(NSRunningApplication),runningApplicationWithProcessIdentifier:pid];
        if running.is_null() {
            return Err("[BLOCKED_APP_NOT_FOUND] 计算器未运行".into());
        }
        let identifier: *const NSString = msg_send![running, bundleIdentifier];
        if identifier.is_null() || (*identifier).to_string() != "com.apple.calculator" {
            return Err("[BLOCKED_APP_NOT_FOUND] 未确认系统计算器，未执行算式".into());
        }
        if !CGPreflightPostEventAccess() {
            return Err("[BLOCKED_PERMISSION_AX] 请允许辅助功能控制，未执行算式".into());
        }
        let (app, window) = target(pid)?;
        let editor = calculator_editor(&window, cancel)?;
        let frame = frame_of(editor.0).ok_or("无法确认计算器显示区域")?;
        timing.record("editor", serde_json::json!({"keys":keys.len()}));
        let verify = || -> Result<(), String> {
            cancel.check()?;
            if !frontmost(pid) || !same_element(Some(&window), current_window(app.0)?.as_ref()) {
                return Err("[BLOCKED_WINDOW_NOT_READY] 计算器窗口已改变，已停止输入".into());
            }
            Ok(())
        };
        let send_key = |code, flags| -> Result<(), String> {
            verify()?;
            post(pid, CGEventCreateKeyboardEvent(NIL, code, true), flags, cancel, lease)?;
            post_raw(pid, CGEventCreateKeyboardEvent(NIL, code, false), flags, cancel)
        };
        let wait_value = |predicate: &dyn Fn(&str) -> bool| -> Result<String, String> {
            let start = Instant::now();
            loop {
                verify()?;
                if let Ok(actual) = calculator_value(&editor, cancel)
                    && predicate(&actual)
                {
                    return Ok(actual);
                }
                if start.elapsed() >= Duration::from_millis(650) {
                    return Err("计算器主显示区未返回预期状态，已停止避免重复提交".into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let (reply, rx) = mpsc::channel();
        let deadline = Instant::now() + task::CONFIRM;
        notify(Notice::Confirm(
            Bounds(
                frame.origin.x,
                size.height - frame.origin.y - frame.size.height,
                frame.size.width,
                frame.size.height,
            ),
            format!("计算器 · {expression}"),
            reply,
            deadline,
        ));
        task::await_permission(rx, deadline, cancel)?;
        timing.record("confirmed", serde_json::json!({}));
        if let Some(previous) = expected_previous {
            let previous = crate::services::calculator::normalized_display(previous);
            wait_value(&|actual| actual == previous)?;
            timing.record("previous_verified", serde_json::json!({}));
        }
        // Clear only the current entry, leaving calculator history untouched.
        send_key(53, 0)?;
        wait_value(&|value| value == "0")?;
        timing.record("cleared", serde_json::json!({}));
        for (code, flags) in keys {
            send_key(code, flags)?;
            std::thread::sleep(Duration::from_millis(12));
        }
        wait_value(&|value| value == expression)?;
        timing.record("expression_verified", serde_json::json!({}));
        send_key(36, 0)?;
        let result = wait_value(&|value| value != expression && value.parse::<f64>().is_ok_and(f64::is_finite))?;
        verify()?;
        timing.record("result_verified", serde_json::json!({}));
        notify(Notice::Verified(format!("计算器主显示区已核对：{result}")));
        Ok(format!("计算器显示结果：{expression} = {result}"))
    })
}
