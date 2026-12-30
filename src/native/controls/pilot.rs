// [INPUT]: 视觉动作计划与屏幕状态。
// [OUTPUT]: 逐步驱动屏幕操作并返回回执。
// [POS]: 由 workflow 调用单步屏幕操作。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// The planner never receives a keyboard device, shell, or raw AX handle.
// Only a reviewed action against the same foreground window can be dispatched.
use super::*;
use crate::desktop::coordinator::ActionLease;
use crate::task::{self, Notice};
use serde::Deserialize;
use std::sync::mpsc;

unsafe extern "C" {
    fn AXUIElementCopyElementAtPosition(app: Obj, x: f32, y: f32, node: *mut Obj) -> i32;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGEventCreateMouseEvent(source: Obj, kind: u32, point: NSPoint, button: u32) -> Obj;
    fn CGEventCreateKeyboardEvent(source: Obj, key: u16, down: bool) -> Obj;
    fn CGEventCreateScrollWheelEvent2(source: Obj, unit: u32, count: u32, y: i32, x: i32, z: i32) -> Obj;
    fn CGEventSetFlags(event: Obj, flags: u64);
    fn CGEventSetLocation(event: Obj, point: NSPoint);
    fn CGEventSetIntegerValueField(event: Obj, field: u32, value: i64);
    // Session-level post: reaches apps running a menu-tracking loop, which
    // CGEventPostToPid does not (menu events bypass the per-process queue).
    fn CGEventPost(tap: u32, event: Obj);
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "action", rename_all = "lowercase")]
pub(crate) enum Decision {
    Point { x: u16, y: u16, note: String },
    Click { x: u16, y: u16 },
    Double { x: u16, y: u16 },
    Right { x: u16, y: u16 },
    Drag { x: u16, y: u16, to_x: u16, to_y: u16 },
    Scroll { x: u16, y: u16, lines: i32 },
    Key { key: String },
    Type { text: String },
    Done { note: String },
    Stop { note: String },
}
fn chord(key: &str) -> Option<(u16, u64)> {
    let command = 1 << 20;
    // Models write the long modifier names (command+2, control+a); normalize
    // before matching so a correct shortcut is never rejected as unsupported.
    let key = key
        .to_ascii_lowercase()
        .replace("command+", "cmd+")
        .replace("control+", "ctrl+")
        .replace("option+", "alt+");
    const DIGITS: &[(&str, u16)] = &[
        ("0", 29),
        ("1", 18),
        ("2", 19),
        ("3", 20),
        ("4", 21),
        ("5", 23),
        ("6", 22),
        ("7", 26),
        ("8", 28),
        ("9", 25),
    ];
    let digit = |d: &str| DIGITS.iter().find(|(k, _)| *k == d).map(|(_, c)| *c);
    Some(match key.as_str() {
        "tab" => (48, 0),
        "shift+tab" => (48, 1 << 17),
        "escape" => (53, 0),
        "return" | "enter" => (36, 0),
        "left" => (123, 0),
        "right" => (124, 0),
        "up" => (126, 0),
        "down" => (125, 0),
        "pageup" => (116, 0),
        "pagedown" => (121, 0),
        "delete" | "backspace" => (51, 0),
        "space" => (49, 0),
        "cmd+f" => (3, command),
        "cmd+l" => (37, command),
        "cmd+t" => (17, command),
        "cmd+n" => (45, command),
        "cmd+s" => (1, command),
        "cmd+a" => (0, command),
        "cmd+z" => (6, command),
        "cmd+w" => (13, command),
        "cmd+q" => (12, command),
        "cmd+c" => (8, command),
        "cmd+v" => (9, command),
        "cmd+x" => (7, command),
        "cmd+p" => (35, command),
        "cmd+o" => (31, command),
        "cmd+r" => (15, command),
        "cmd+h" => (4, command),
        "cmd+m" => (46, command),
        "cmd+comma" | "cmd+," => (43, command),
        "cmd+plus" => (24, command),
        "cmd+minus" => (27, command),
        "cmd+shift+]" => (30, command | (1 << 17)),
        "cmd+shift+[" => (33, command | (1 << 17)),
        other => {
            // cmd+<digit> drives app modes (Calculator cmd+2 = 科学), and a
            // bare digit types itself into the focused control.
            if let Some(rest) = other.strip_prefix("cmd+") {
                let code = digit(rest)?;
                (code, command)
            } else if let Some(code) = digit(other) {
                (code, 0)
            } else {
                return None;
            }
        }
    })
}
fn point(size: NSSize, x: u16, y: u16) -> Result<NSPoint, String> {
    if x >= 1000 || y >= 1000 || size.width <= 0. || size.height <= 0. {
        return Err("目标超出主屏范围".into());
    }
    Ok(NSPoint::new(
        size.width * x as f64 / 1000.,
        size.height * y as f64 / 1000.,
    ))
}
impl Decision {
    fn target(&self, size: NSSize) -> Result<Option<NSPoint>, String> {
        use Decision::*;
        match self {
            Click { x, y }
            | Double { x, y }
            | Right { x, y }
            | Drag { x, y, .. }
            | Scroll { x, y, .. }
            | Point { x, y, .. } => point(size, *x, *y).map(Some),
            _ => Ok(None),
        }
    }
    fn caption(&self) -> Result<String, String> {
        use Decision::*;
        Ok(match self {
            Click { x, y } => format!("单击标记处 ({x}, {y})"),
            Double { x, y } => format!("双击标记处 ({x}, {y})"),
            Right { x, y } => format!("右键点击标记处 ({x}, {y})"),
            Drag { x, y, to_x, to_y } => format!("拖动 ({x}, {y}) → ({to_x}, {to_y})"),
            Scroll { lines, .. } if (1..=12).contains(&lines.unsigned_abs()) => format!(
                "向{}滚动 {} 行",
                if *lines > 0 { "上" } else { "下" },
                lines.unsigned_abs()
            ),
            Key { key } if chord(key).is_some() => format!("按键 {key}"),
            Type { text }
                if !text.is_empty()
                    && text.chars().count() <= task::AGENT_EDIT_TEXT_MAX
                    && !text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t')) =>
            {
                format!("替换当前文本框内容为「{text}」")
            }
            Done { note } if !note.is_empty() && note.chars().count() <= 4000 => note.clone(),
            Point { note, .. } | Stop { note } if !note.is_empty() && note.chars().count() <= 500 => note.clone(),
            _ => return Err("模型返回了不支持的动作或参数".into()),
        })
    }
}
pub(in crate::native) fn shortcut(raw: &str) -> Option<String> {
    let phrase = crate::desktop::navigation::command_body(raw).trim_end_matches(['。', '！', '!']);
    let key = match phrase {
        "向下翻页" | "向下滚动" | "向下滚动一页" | "下一页" | "往下翻一页" => "pagedown",
        "向上翻页" | "向上滚动" | "向上滚动一页" | "上一页" | "往上翻一页" => "pageup",
        "全选" | "全选文字" => "cmd+a",
        "新建标签页" | "打开新标签页" => "cmd+t",
        "聚焦地址栏" => "cmd+l",
        "按回车" | "按下回车键" => "return",
        "放大页面" => "cmd+plus",
        "缩小页面" => "cmd+minus",
        _ => phrase
            .strip_prefix("按下")
            .or_else(|| phrase.strip_prefix("按"))?
            .trim(),
    };
    let key = key.to_ascii_lowercase().replace("command", "cmd").replace(' ', "");
    chord(&key).map(|_| key)
}
pub(in crate::native) fn key_step(
    pid: i32,
    size: NSSize,
    key: &str,
    cancel: &Cancel,
    lease: ActionLease,
    mut notify: impl FnMut(Notice),
) -> Result<String, String> {
    let action = Decision::Key { key: key.into() };
    let _ =
        objc2::rc::autoreleasepool(|_| unsafe { step(pid, size, &action, cancel, lease, &mut notify, None, None) })?;
    let result = format!("已向目标应用提交按键 {key}");
    notify(Notice::Progress(result.clone()));
    Ok(result)
}

// Validate a supported key or shortcut before a caller marks an action as
// pending. This is pure option/window validation and dispatches no events.
pub(in crate::native) fn validate_key(key: &str) -> Result<(), String> {
    chord(key).map(|_| ()).ok_or_else(|| "未支持此快捷键".into())
}

// Scroll the verified foreground window without asking the model to invent a
// screen coordinate. The event is anchored at the current window centre, so a
// window move between observation and execution is rejected by `step`.
pub(in crate::native) fn scroll_step(
    pid: i32,
    size: NSSize,
    lines: i32,
    cancel: &Cancel,
    lease: ActionLease,
    expected: Option<&WindowRead>,
    mut notify: impl FnMut(Notice),
) -> Result<(String, video::FrameMark), String> {
    if !(1..=12).contains(&lines.unsigned_abs()) {
        return Err("滚动行数必须在 -12 到 -1 或 1 到 12 之间".into());
    }
    let resolved = unsafe { resolved_target(pid)? };
    let Some(window) = resolved.ax_window.as_ref() else {
        return frame_scroll_step(pid, size, lines, cancel, lease, expected, notify);
    };
    let frame = resolved.frame;
    if expected.is_some_and(|read| {
        !read.matches_window(Some(window), resolved.cg, frame)
            || read.capture != video::current_capture()
            || !video::capture_is_current(read.capture)
    }) {
        return Err("窗口或屏幕感知已变化，滚动未提交，请重新读取目标窗口".into());
    }
    let region = expected.map_or(frame, |read| read.region);
    let x = ((region.origin.x + region.size.width / 2.) / size.width * 1000.)
        .round()
        .clamp(0., 999.) as u16;
    let y = ((region.origin.y + region.size.height / 2.) / size.height * 1000.)
        .round()
        .clamp(0., 999.) as u16;
    let action = Decision::Scroll { x, y, lines };
    let identity = resolved.identity(pid);
    let (watermark, _, _) = objc2::rc::autoreleasepool(|_| unsafe {
        step(pid, size, &action, cancel, lease, &mut notify, None, Some(&identity))
    })?;
    let result = format!(
        "已向{}滚动 {} 行",
        if lines > 0 { "上" } else { "下" },
        lines.unsigned_abs()
    );
    notify(Notice::Progress(result.clone()));
    Ok((result, watermark))
}

fn frame_scroll_step(
    pid: i32,
    size: NSSize,
    lines: i32,
    cancel: &Cancel,
    lease: ActionLease,
    expected: Option<&WindowRead>,
    mut notify: impl FnMut(Notice),
) -> Result<(String, video::FrameMark), String> {
    require_event_permission()?;
    let verify = |expected: Option<&WindowRead>| -> Result<(ResolvedWindow, NSPoint), String> {
        cancel.check()?;
        let resolved = unsafe { resolved_target(pid)? };
        if resolved.ax_window.is_some() {
            return Err("目标窗口已恢复辅助功能窗口，请重新读取后滚动".into());
        }
        if !unsafe { frontmost(pid) } {
            return Err("目标应用已离开前台，滚动未提交".into());
        }
        if let Some(read) = expected {
            if read.capture != video::current_capture()
                || !video::capture_is_current(read.capture)
                || !read.matches_window(None, resolved.cg, resolved.frame)
            {
                return Err("窗口或屏幕感知已变化，滚动未提交，请重新读取目标窗口".into());
            }
        }
        let region = expected.map_or(resolved.frame, |read| read.region);
        if region.size.width < MIN_CG_WINDOW_SIDE || region.size.height < MIN_CG_WINDOW_SIDE {
            return Err("目标窗口范围过小，滚动未提交".into());
        }
        let at = NSPoint::new(
            region.origin.x + region.size.width / 2.,
            region.origin.y + region.size.height / 2.,
        );
        if unsafe { visible_owner(at) } != Some(pid) {
            return Err("滚动目标被遮挡或无法核实归属，未提交滚轮事件".into());
        }
        Ok((resolved, at))
    };
    let (_, at) = verify(expected)?;
    let (tx, rx) = mpsc::channel();
    let deadline = Instant::now() + task::CONFIRM;
    let caption = format!(
        "向{}滚动 {} 行",
        if lines > 0 { "上" } else { "下" },
        lines.unsigned_abs()
    );
    notify(Notice::Confirm(
        Bounds(at.x - 12., size.height - at.y - 12., 24., 24.),
        caption,
        tx,
        deadline,
    ));
    task::await_permission(rx, deadline, cancel)?;
    let (resolved, at) = verify(expected)?;
    let (_, at_after) = verify(expected)?;
    if at_after != at || !unsafe { frontmost(pid) } || unsafe { visible_owner(at) } != Some(pid) {
        return Err("滚动目标在提交前变化，未提交滚轮事件".into());
    }
    let now = unsafe { resolved_target(pid)? };
    if now.cg != resolved.cg || now.frame != resolved.frame || now.ax_window.is_some() {
        return Err("滚动目标在提交前变化，未提交滚轮事件".into());
    }
    cancel.check()?;
    if !unsafe { frontmost(pid) } || unsafe { visible_owner(at) } != Some(pid) {
        return Err("滚动目标在提交前变化，未提交滚轮事件".into());
    }
    let watermark = video::current_frame();
    unsafe { scroll_session(pid, at, lines, cancel, lease)? };
    let result = format!(
        "已向{}滚动 {} 行",
        if lines > 0 { "上" } else { "下" },
        lines.unsigned_abs()
    );
    notify(Notice::Progress(result.clone()));
    Ok((result, watermark))
}
// Replace the focused editable text field/area with literal text.
pub(in crate::native) fn type_step(
    pid: i32,
    size: NSSize,
    text: &str,
    cancel: &Cancel,
    lease: ActionLease,
    mut notify: impl FnMut(Notice),
) -> Result<(String, bool), String> {
    let action = Decision::Type { text: text.into() };
    let (_, verified, _) =
        objc2::rc::autoreleasepool(|_| unsafe { step(pid, size, &action, cancel, lease, &mut notify, None, None) })?;
    if !verified {
        return Err("输入未完成精确 AXValue 读回，已停止且不再使用模糊成功".into());
    }
    let result = format!(
        "已通过 AXValue 精确读回当前输入框 {} 字，内容与预期完整一致。",
        text.chars().count()
    );
    notify(Notice::Verified(result.clone()));
    Ok((result, verified))
}

pub(in crate::native) fn run(
    pid: i32,
    size: NSSize,
    profile: Profile,
    goal: &str,
    mode: Mode,
    cancel: &Cancel,
    lease: ActionLease,
    notify: impl FnMut(Notice),
) -> Result<String, String> {
    run_with_receipt(pid, size, profile, goal, mode, cancel, lease, notify).map(|run| run.message)
}

pub(in crate::native) fn run_with_receipt(
    pid: i32,
    size: NSSize,
    profile: Profile,
    goal: &str,
    mode: Mode,
    cancel: &Cancel,
    lease: ActionLease,
    mut notify: impl FnMut(Notice),
) -> Result<ScreenRun, String> {
    let image = mode.image;
    let mut progress = ProgressGuard::default();
    let mut prefer_stream = true;
    drive(
        pid,
        size,
        cancel,
        lease,
        mode,
        &mut notify,
        |history, after, tell, committed| {
            let timing = crate::diagnostics::performance::Span::new("screen_round");
            let (data, reference) = video::observation(image, after, cancel)?;
            timing.record("observed", serde_json::json!({"image":image}));
            if !image && data == "[]" {
                return Err("没有识别到屏幕文字，可用支持视觉的模型尝试看图操作".into());
            }
            progress.observe(&data, committed)?;
            let mut body = request(&profile, goal, history, data, image);
            if mode.read_only {
                body["messages"][0]["content"] = serde_json::json!(format!(
                    "{SYSTEM}\n本次是只读核验：只能返回 done、stop 或 point，禁止点击、滚动、按键、拖动和输入。"
                ));
            }
            reference.check()?;
            tell(Notice::Progress(format!(
                "看屏协作 · 第 {} 轮 · 等待模型判断",
                history.len() + 1
            )));
            let start = Instant::now();
            let answer = ask(&profile, body, cancel, timing.id(), prefer_stream)?;
            prefer_stream = answer.streaming;
            tell(Notice::Usage(answer.usage));
            let action = answer.action?;
            check_mode(&action, mode.read_only)?;
            reference.check()?;
            reference.report(start.elapsed());
            timing.record("decision", serde_json::json!({"model_ms":start.elapsed().as_millis()}));
            Ok((action, Some(reference)))
        },
    )
}

pub(in crate::native) struct ScreenRun {
    pub message: String,
    pub receipt: video::ActionReceipt,
}

#[derive(Default)]
struct ProgressGuard {
    observation: Option<String>,
    last: Option<Decision>,
    unchanged: usize,
}
impl ProgressGuard {
    fn observe(&mut self, observation: &str, committed: Option<&Decision>) -> Result<(), String> {
        if committed.is_some_and(|a| matches!(a, Decision::Scroll { .. } | Decision::Key { .. }))
            && self.observation.as_deref() == Some(observation)
        {
            self.unchanged = if self.last.as_ref() == committed {
                self.unchanged + 1
            } else {
                1
            };
        } else {
            self.unchanged = 0;
        }
        self.observation = Some(observation.to_owned());
        self.last = committed.cloned();
        if self.unchanged >= 2 {
            return Err("连续滚动或按键后仍未观察到内容变化，已停止重试；当前结果尚未核实".into());
        }
        Ok(())
    }
}

fn drive(
    pid: i32,
    size: NSSize,
    cancel: &Cancel,
    lease: ActionLease,
    mode: Mode,
    notify: &mut impl FnMut(Notice),
    mut decide: impl FnMut(
        &[String],
        Option<video::FrameMark>,
        &mut dyn FnMut(Notice),
        Option<&Decision>,
    ) -> Result<(Decision, Option<video::Reference>), String>,
) -> Result<ScreenRun, String> {
    let mut history = Vec::new();
    let mut previous = None;
    let mut after = None;
    let mut committed = None;
    let mut receipt = video::ActionReceipt::default();
    for i in 1..=12 {
        cancel.check()?;
        notify(Notice::Progress(format!("看屏协作 · 第 {i} 轮 · 正在观察")));
        // Visual operation must remain available for custom-drawn and sparse
        // AX windows. A complete AX view is still kept as the strictest
        // baseline, while sparse views fall back to the independently
        // verifiable PID/CGWindow/frame identity below.
        let baseline = match observe::read(pid, cancel, true) {
            Ok(view) => Some(view),
            Err(error) if baseline_observation_fatal(&error) => return Err(error),
            // Sparse/incomplete AX is expected on custom-drawn surfaces. The
            // independently verified PID/CGWindow/frame identity below is the
            // fallback baseline, never a silent permission or cancellation.
            Err(_) => None,
        };
        let baseline_ready = baseline
            .as_ref()
            .is_some_and(|view| action_baseline_ready(view.is_action_ready(), view.fingerprint()));
        let expected_fingerprint = baseline.as_ref().map_or(0, |view| view.fingerprint());
        let resolved = objc2::rc::autoreleasepool(|_| unsafe { resolved_target(pid) })?;
        let expected_target = resolved.identity(pid);
        let window = resolved
            .ax_window
            .as_ref()
            .map(|window| Owned(unsafe { CFRetain(window.0) }));
        let focus = objc2::rc::autoreleasepool(|_| unsafe { attr(resolved.app.0, "AXFocusedUIElement") });
        let focused_window = window.as_ref().is_some_and(|window| {
            objc2::rc::autoreleasepool(|_| unsafe {
                current_window(resolved.app.0)
                    .ok()
                    .flatten()
                    .is_some_and(|current| CFEqual(window.0, current.0))
            })
        });
        let prior_action = committed.take();
        let (action, reference) = decide(&history, after, notify, prior_action.as_ref())?;
        cancel.check()?;
        let caption = action.caption()?;
        let current = objc2::rc::autoreleasepool(|_| unsafe { resolved_target(pid) })?;
        if !expected_target.matches(pid, &current)
            || focused_window
                && current.ax_window.as_ref().is_none_or(|now| {
                    window
                        .as_ref()
                        .is_none_or(|window| !unsafe { CFEqual(window.0, now.0) })
                })
        {
            return Err("等待模型时窗口或输入焦点变化，动作未提交，已停止".into());
        }
        let focus_changed = matches!(action, Decision::Key { .. } | Decision::Type { .. })
            && (focus.is_none()
                || !unsafe {
                    same_element(
                        focus.as_ref(),
                        objc2::rc::autoreleasepool(|_| attr(current.app.0, "AXFocusedUIElement")).as_ref(),
                    )
                });
        if focus_changed {
            return Err("等待模型时输入焦点变化，动作未提交，已停止".into());
        }
        if baseline_ready {
            let structure_matches = baseline
                .as_ref()
                .expect("baseline_ready requires a baseline")
                .structure_matches(pid, expected_fingerprint, true, cancel)?;
            if !structure_guard_accepts(baseline_ready, expected_fingerprint, structure_matches) {
                return Err("等待模型时窗口、输入焦点或控件结构发生变化，动作未提交；请重新观察后再操作".into());
            }
        } else if matches!(action, Decision::Type { .. }) && focus.is_none() {
            return Err("当前窗口没有可核实的 AX 输入焦点，不能盲派发文本输入".into());
        }
        match action {
            Decision::Done { note } => {
                return Ok(ScreenRun {
                    message: format!("模型根据画面判断：{note}"),
                    receipt,
                });
            }
            Decision::Stop { note } => {
                return Err(format!("{}{note}", crate::harness::VISUAL_STOP));
            }
            Decision::Point { x, y, note } => {
                let at = point(size, x, y)?;
                if let Some(reference) = &reference {
                    reference.verify(size, at)?;
                }
                notify(Notice::Located(
                    Bounds(at.x - 22., size.height - at.y - 13., 44., 26.),
                    note.clone(),
                ));
                return Ok(ScreenRun { message: note, receipt });
            }
            _ => {}
        }
        // Surface the intent before the action lands: the card shows what is
        // about to happen, the Verified notice below reports what did happen.
        notify(Notice::Progress(format!("第 {i} 轮 · {caption}")));
        if previous.as_ref() == Some(&action) && !matches!(action, Decision::Scroll { .. } | Decision::Key { .. }) {
            return Err("模型重复了上一步操作，已停止，请核对屏幕".into());
        }
        let dispatch_checkpoint = cancel.dispatch_checkpoint();
        let outcome = objc2::rc::autoreleasepool(|_| unsafe {
            step(
                pid,
                size,
                &action,
                cancel,
                lease,
                notify,
                reference.as_ref(),
                Some(&expected_target),
            )
        });
        let dispatched = cancel.dispatched_since(dispatch_checkpoint);
        let (before_dispatch, action_receipt) = match outcome {
            Ok((watermark, _, receipt)) => (watermark, receipt),
            Err(e) => {
                // Once a dispatcher crossed the native mutation boundary, a
                // later verification error must never be retried by another
                // model round inside the same tool call.
                if single_action_step(mode, false, dispatched) == DriveStep::Stop {
                    return Err(format!(
                        "动作可能已提交但未完成核验：{caption}；{e}。本调用已停止继续操作，请重新观察结果，不会自动重试"
                    ));
                }
                // Menus and popovers opened by the previous action change pixels
                // near the next target without invalidating the intent. Re-observe
                // on the next round instead of aborting the whole run.
                if !e.contains("画面已变化") {
                    return Err(e);
                }
                notify(Notice::Progress("目标附近画面已变化 · 重新观察".to_string()));
                history.push(format!("{caption} 未提交：目标附近画面已变化，已重新观察"));
                continue;
            }
        };
        receipt = action_receipt;
        after = Some(before_dispatch);
        committed = Some(action.clone());
        previous = Some(action);
        history.push(format!("已提交 {caption}，请检查本轮画面"));
        notify(Notice::Progress(format!("动作已提交 · {caption}")));
        if single_action_step(mode, true, dispatched) == DriveStep::Stop {
            return Ok(ScreenRun {
                message: format!("动作已提交：{caption}。本调用已停止继续操作，请重新观察并核验结果"),
                receipt,
            });
        }
    }
    Err("已达 12 轮上限，未核实整个任务".into())
}

mod calculator_ui;
pub(in crate::native) use calculator_ui::*;
mod windows;
pub(in crate::native) use windows::*;
mod input_events;
pub(in crate::native) use input_events::*;
mod decision;
pub(in crate::native) use decision::*;
mod screen_read;
pub(in crate::native) use screen_read::*;
#[cfg(test)]
mod tests;

mod office;
pub(in crate::native) use office::*;
