// Only the worker owns AX references. No Cocoa objects cross the channel.
use super::*;
use crate::scene::{self, Region};
use crate::task::{Bounds, Cancel, Desktop, Op, Step};
use std::{sync::atomic::Ordering, time::Duration};
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> Obj;
    fn AXUIElementCopyAttributeValue(el: Obj, k: Obj, v: *mut Obj) -> i32;
    fn AXUIElementPerformAction(el: Obj, k: Obj) -> i32;
    fn AXValueGetValue(el: Obj, t: u32, v: *mut c_void) -> bool;
    fn AXValueGetTypeID() -> usize;
    fn AXUIElementSetMessagingTimeout(el: Obj, t: f32) -> i32;
    fn CFGetTypeID(o: Obj) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFRelease(o: Obj);
    fn CFRetain(o: Obj) -> Obj;
    fn CFEqual(a: Obj, b: Obj) -> bool;
}
struct Owned(Obj);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
unsafe fn attr(o: Obj, k: &str) -> Option<Owned> {
    let mut v = NIL;
    if AXUIElementCopyAttributeValue(o, Retained::as_ptr(&ns(k)) as Obj, &mut v) == 0
        && !v.is_null()
    {
        Some(Owned(v))
    } else {
        None
    }
}
unsafe fn string(o: Obj, k: &str) -> String {
    attr(o, k)
        .filter(|v| CFGetTypeID(v.0) == CFStringGetTypeID())
        .map(|v| (&*(v.0 as *const NSString)).to_string())
        .unwrap_or_default()
}
unsafe fn boolean(o: Obj, k: &str) -> Option<bool> {
    let v = attr(o, k)?;
    let ty = CFGetTypeID(v.0);
    if ty != CFBooleanGetTypeID() && ty != CFNumberGetTypeID() {
        return None;
    }
    let n: i32 = msg_send![v.0, intValue];
    match n {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}
pub struct Target {
    node: Owned,
    window: Owned,
    frame: NSRect,
    value: Option<bool>,
}
pub struct Ax {
    pid: i32,
    tx: UiSender,
    id: u64,
    screen: NSSize,
    after: u64,
}
impl Ax {
    pub(super) fn new(pid: i32, tx: UiSender, id: u64, screen: NSSize) -> Self {
        Self {
            pid,
            tx,
            id,
            screen,
            after: 0,
        }
    }

    unsafe fn lookup(
        &self,
        step: &Step,
        cancel: &Cancel,
    ) -> Result<Option<(Target, Bounds)>, String> {
        if self.pid <= 0 || self.pid == std::process::id() as i32 {
            return Err("请先切换到目标应用，再唤起面板".into());
        }
        if !AXIsProcessTrusted() {
            return Err("请在隐私与安全性 → 辅助功能中授权".into());
        }
        let ptr = AXUIElementCreateApplication(self.pid);
        if ptr.is_null() {
            return Err("目标应用已退出".into());
        }
        let app = Owned(ptr);
        AXUIElementSetMessagingTimeout(app.0, 0.08);
        let Some(window) = attr(app.0, "AXFocusedWindow") else {
            return Ok(None);
        };
        let mut nodes = vec![Owned(CFRetain(window.0))];
        let mut candidates = Vec::new();
        let mut zones = Vec::new();
        let label = scene::target(&step.label);
        let anchor = scene::relation(&step.label).map(|v| v.0);
        let spatial = label != step.label;
        if label.is_empty() || anchor == Some("") || anchor == Some(label) {
            return Err("请明确参照文字和目标".into());
        }
        let start = Instant::now();
        let mut n = 0;
        while let Some(node) = nodes.pop() {
            cancel.check()?;
            n += 1;
            if n > 900 || start.elapsed().as_millis() > 700 {
                return Err("窗口过于复杂，无法确认唯一控件".into());
            }
            let role = string(node.0, "AXRole");
            let supported = match step.op {
                Op::Enable | Op::Disable => role == "AXCheckBox",
                Op::Press => role == "AXButton",
                _ => matches!(
                    role.as_str(),
                    "AXButton"
                        | "AXCheckBox"
                        | "AXLink"
                        | "AXRadioButton"
                        | "AXPopUpButton"
                        | "AXStaticText"
                ),
            };
            let is_text = role == "AXStaticText";
            let can_anchor = anchor.is_some()
                && (is_text || matches!(role.as_str(), "AXButton" | "AXLink" | "AXCheckBox"));
            let (candidate, reference) = if supported || can_anchor {
                let title = string(node.0, "AXTitle");
                let desc = if title != label || can_anchor {
                    string(node.0, "AXDescription")
                } else {
                    String::new()
                };
                let value = if is_text {
                    string(node.0, "AXValue")
                } else {
                    String::new()
                };
                let named = |name: &str| title == name || desc == name || value == name;
                (
                    supported && named(label),
                    can_anchor && anchor.is_some_and(named),
                )
            } else {
                (false, false)
            };
            if candidate || reference {
                if candidate && reference {
                    return Err("目标与参照重叠".into());
                }
                if candidate && !spatial && !candidates.is_empty() {
                    return Err("多个同名控件，请指定所在行或方向".into());
                }
                let mut f = NSRect::default();
                let p = attr(node.0, "AXPosition").ok_or("控件没有位置")?;
                let s = attr(node.0, "AXSize").ok_or("控件没有尺寸")?;
                if CFGetTypeID(p.0) != AXValueGetTypeID()
                    || CFGetTypeID(s.0) != AXValueGetTypeID()
                    || !AXValueGetValue(p.0, 1, (&mut f.origin as *mut NSPoint).cast())
                    || !AXValueGetValue(s.0, 2, (&mut f.size as *mut NSSize).cast())
                    || f.size.width <= 0.
                    || f.size.height <= 0.
                {
                    return Err("无法确定控件位置".into());
                }
                // Normalize AX points to bottom-left coordinates like Vision.
                let region = rect(
                    f.origin.x / self.screen.width,
                    1. - (f.origin.y + f.size.height) / self.screen.height,
                    f.size.width / self.screen.width,
                    f.size.height / self.screen.height,
                );
                if spatial {
                    zones.push(Region {
                        text: if candidate { label } else { anchor.unwrap() }.into(),
                        rect: region,
                    });
                }
                if candidate {
                    candidates.push((node, f, region));
                }
                continue;
            }
            if let Some(children) = attr(node.0, "AXChildren") {
                if CFGetTypeID(children.0) != CFArrayGetTypeID() {
                    return Err("无法读取控件列表".into());
                }
                let count: usize = msg_send![children.0, count];
                if count + nodes.len() > 900 {
                    return Err("控件过多，请缩小操作范围".into());
                }
                for i in 0..count {
                    let child: Obj = msg_send![children.0,objectAtIndex:i];
                    nodes.push(Owned(CFRetain(child)));
                }
            }
        }
        if spatial {
            let Some(hit) = scene::resolve(&zones, &step.label) else {
                return Ok(None);
            };
            candidates.retain(|(_, _, r)| *r == hit);
        }
        if candidates.len() > 1 {
            return Err("多个控件重叠，无法唯一定位".into());
        }
        let Some((node, frame, _)) = candidates.pop() else {
            return Ok(None);
        };
        let value = if step.wanted().is_some() {
            boolean(node.0, "AXValue")
        } else {
            None
        };
        Ok(Some((
            Target {
                node,
                frame,
                window,
                value,
            },
            Bounds(
                frame.origin.x,
                frame.origin.y,
                frame.size.width,
                frame.size.height,
            ),
        )))
    }
}
impl Desktop for Ax {
    type Target = Target;
    fn switch(&mut self, name: &str, launch: bool, cancel: &Cancel) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        let before = video::FRAMES.load(Ordering::Relaxed);
        cancel.check()?;
        self.tx
            .send(Event::Switch(self.id, name.into(), launch, tx))
            .map_err(|_| "界面已退出")?;
        // Main thread enforces the activation deadline and drops the reply on takeover.
        let pid = rx.recv().map_err(|_| "已取消切换")??;
        if pid != self.pid {
            self.after = before
        }
        self.pid = pid;
        cancel.check()
    }
    fn mark(&mut self, label: &str, cancel: &Cancel) -> Result<Bounds, String> {
        let start = Instant::now();
        let mut after = self.after;
        while start.elapsed() < Duration::from_secs(3) {
            cancel.check()?;
            if let Some(b) = video::resolve_latest(label, &mut after)? {
                cancel.check()?;
                return Ok(Bounds(
                    b.origin.x * self.screen.width,
                    (1. - b.origin.y - b.size.height) * self.screen.height,
                    b.size.width * self.screen.width,
                    b.size.height * self.screen.height,
                ));
            }
            std::thread::sleep(Duration::from_millis(16))
        }
        Err(format!("未能唯一定位「{label}」，后续步骤已停止"))
    }
    fn find(&mut self, step: &Step, cancel: &Cancel) -> Result<Option<(Target, Bounds)>, String> {
        objc2::rc::autoreleasepool(|_| unsafe { self.lookup(step, cancel) })
    }
    fn checked(&self, target: &Target) -> Option<bool> {
        target.value
    }
    fn press(&mut self, step: &Step, target: Target, cancel: &Cancel) -> Result<(), String> {
        let (now, _) = self.find(step, cancel)?.ok_or("原目标已消失")?;
        unsafe {
            if !CFEqual(target.node.0, now.node.0)
                || !CFEqual(target.window.0, now.window.0)
                || target.frame != now.frame
                || target.value != now.value
            {
                return Err("目标已变化，取消点击".into());
            }
            if boolean(now.node.0, "AXEnabled") != Some(true) {
                return Err("控件不可用".into());
            }
            cancel.check()?;
            self.after = video::FRAMES.load(Ordering::Relaxed);
            if AXUIElementPerformAction(now.node.0, Retained::as_ptr(&ns("AXPress")) as Obj) == 0 {
                Ok(())
            } else {
                Err("未收到执行成功回执，不会自动重试".into())
            }
        }
    }
}
