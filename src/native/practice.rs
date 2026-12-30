// [INPUT]: 内置练习控件和Desktop协议。
// [OUTPUT]: 模拟定位、点击及状态回读。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Practice shares the task state machine, but can only touch these three in-app controls.
use super::*;
use crate::desktop::coordinator::ActionLease;
use crate::task::{Bounds, Cancel, Desktop, Op, Step};
use std::time::Duration;

pub struct Practice {
    pub window: Obj,
    pub check: Obj,
    pub button: Obj,
    pub result: Obj,
    pub active: bool,
}
#[derive(Clone, Copy, PartialEq)]
pub struct Snapshot {
    label: Item,
    checked: bool,
}
#[derive(Clone, Copy, PartialEq)]
enum Item {
    Save,
    Preview,
    Result,
}
pub struct Request {
    step: Step,
    expected: Option<Snapshot>,
    cancel: Cancel,
    response: Sender<Reply>,
}
type Reply = Result<Option<(Snapshot, Bounds)>, String>;
pub struct Demo(pub UiSender);
impl Demo {
    fn query(&self, step: &Step, expected: Option<Snapshot>, cancel: &Cancel) -> Reply {
        let (tx, rx) = mpsc::channel();
        self.0
            .send(Event::Practice(Request {
                step: step.clone(),
                expected,
                cancel: cancel.clone(),
                response: tx,
            }))
            .map_err(|_| "练习窗口已关闭")?;
        rx.recv_timeout(Duration::from_secs(2)).map_err(|_| {
            cancel.stop();
            "练习控件超时"
        })?
    }
}
impl Desktop for Demo {
    type Target = Snapshot;
    fn find(&mut self, step: &Step, cancel: &Cancel) -> Reply {
        self.query(step, None, cancel)
    }
    fn checked(&self, target: &Snapshot) -> Option<bool> {
        Some(target.checked)
    }
    fn press(&mut self, step: &Step, target: Snapshot, cancel: &Cancel, _lease: ActionLease) -> Result<(), String> {
        self.query(step, Some(target), cancel)?.ok_or("练习目标已变化")?;
        Ok(())
    }
}
impl Practice {
    pub unsafe fn respond(&self, r: Request) {
        let result = self.apply(&r);
        let _ = r.response.send(result);
    }
    unsafe fn apply(&self, r: &Request) -> Reply {
        r.cancel.check()?;
        if !self.active {
            return Err("练习已结束".into());
        }
        let (item, view) = match r.step.label.as_str() {
            "自动保存" if r.step.op != Op::Press => (Item::Save, self.check),
            "预览" if r.step.wanted().is_none() => (Item::Preview, self.button),
            "预览完成" if !r.step.modifies() && text(self.result) == "预览完成" => (Item::Result, self.result),
            _ => return Ok(None),
        };
        let state: isize = msg_send![self.check, state];
        let snap = Snapshot {
            label: item,
            checked: state == 1,
        };
        if let Some(expected) = r.expected {
            if expected != snap || !r.step.modifies() {
                return Err("练习目标已变化，请重新下达任务".into());
            }
            r.cancel.check()?;
            match item {
                Item::Save => {
                    let _: () = msg_send![view,setState:if snap.checked{0isize}else{1isize}];
                }
                Item::Preview => set(self.result, "预览完成"),
                Item::Result => return Err("不可操作".into()),
            }
        }
        let f: NSRect = msg_send![view, frame];
        let f: NSRect = msg_send![self.window,convertRect:f,toView:NIL];
        let panel: Obj = msg_send![self.window, window];
        let f: NSRect = msg_send![panel,convertRectToScreen:f];
        Ok(Some((
            snap,
            Bounds(
                f.origin.x,
                screen_height() - f.origin.y - f.size.height,
                f.size.width,
                f.size.height,
            ),
        )))
    }
}
impl App {
    pub(super) unsafe fn toggle_demo(&mut self, show: bool) {
        self.stop();
        self.last_label = None;
        self.demo.active = show;
        let _: () = msg_send![self.island.scroll,setFrame:rect(18.,150.,500.,if show{144.}else{226.})];
        self.refresh_surface();
        let p = &self.demo;
        if show {
            let _: () = msg_send![p.check,setState:0isize];
            set(p.result, "尚未预览");
            island::hide(p.window, false);
            set(self.entry, "勾选 自动保存，然后点击 预览，然后等待 预览完成");
            set(self.status, "练习模式 · 点发送，再按提示逐步确认");
        } else {
            island::hide(p.window, true);
            set(self.entry, "");
            set(self.status, "已退出练习 · 已切回桌面");
        }
    }
}
