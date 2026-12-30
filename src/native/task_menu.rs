// [INPUT]: AppKit 菜单、任务版本、分流请求和会话队列。
// [OUTPUT]: 菜单栏与窗口共用的任务控制和显示模式。
// [POS]: 主线程读取实时状态，控制命令经 App 进入同一执行入口。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
use input_router::Decision;
use island::Surface;

unsafe extern "C-unwind" fn update(_: &AnyObject, _: Sel, menu: Obj) {
    dispatch(|app| app.populate_menu(menu));
}
pub(super) unsafe fn register(b: &mut ClassBuilder) {
    b.add_method(sel!(menuNeedsUpdate:), update as unsafe extern "C-unwind" fn(_, _, _));
}
unsafe fn menu_for(delegate: Obj) -> Retained<AnyObject> {
    let menu: Retained<AnyObject> = msg_send![class!(NSMenu), new];
    let _: () = msg_send![&*menu,setAutoenablesItems:Bool::NO];
    let _: () = msg_send![&*menu,setDelegate:delegate];
    menu
}
// 弹出菜单会进入嵌套事件循环。必须先释放 APP 的 RefCell 借用。
pub(super) unsafe fn popup(sender: Obj) {
    let delegate: Obj = msg_send![sender, target];
    let menu = menu_for(delegate);
    let _: Bool = msg_send![&*menu,popUpMenuPositioningItem:NIL,atLocation:NSPoint::new(0.,0.),inView:sender];
}
pub(super) unsafe fn pinned() -> bool {
    let pinned: Bool = msg_send![defaults(),boolForKey:&*ns("oriwakePinned")];
    pinned.as_bool()
}
pub(super) unsafe fn apply_level(w: Obj, pin: bool) {
    let _: () = msg_send![w,setFloatingPanel:Bool::from(pin)];
    let _: () = msg_send![w,setLevel:if pin {3isize}else{0isize}];
    let _: () = msg_send![w,setCollectionBehavior:if pin {257usize}else{0usize}];
}
impl App {
    pub(super) unsafe fn install_tray(&mut self) {
        let bar: Obj = msg_send![class!(NSStatusBar), systemStatusBar];
        let item: Retained<AnyObject> = msg_send![bar,statusItemWithLength:-1f64];
        self.tray = Retained::into_raw(item);
        let delegate: Obj = msg_send![self.entry, target];
        let menu = menu_for(delegate);
        let _: () = msg_send![self.tray,setMenu:&*menu];
        let button: Obj = msg_send![self.tray, button];
        let img: Obj = msg_send![class!(NSImage),imageWithSystemSymbolName:&*ns("sailboat.fill"),accessibilityDescription:&*ns("Oriwake")];
        let _: () = msg_send![button,setImage:img];
        let _: () = msg_send![button,setImagePosition:2usize];
        self.update_tray();
    }
    pub(super) unsafe fn update_tray(&self) {
        if self.tray.is_null() {
            return;
        }
        let button: Obj = msg_send![self.tray, button];
        let state = if self.terminal_review() && !self.guided_paused() && !self.input_router.busy() {
            " 待确认"
        } else if self.input_router.busy() {
            " 分流"
        } else if self.suspended.is_some() || self.guided_paused() {
            " 暂停"
        } else if self.job.is_some() {
            " 执行中"
        } else if self.mic_on {
            " 聆听"
        } else if self.session.has_queued() {
            " 队列"
        } else {
            ""
        };
        let _: () = msg_send![button,setTitle:&*ns(state)];
        let _: () = msg_send![button,setToolTip:&*ns(&format!("Oriwake · {}",text(self.status)))];
    }
    pub(super) unsafe fn populate_menu(&self, menu: Obj) {
        let _: () = msg_send![menu, removeAllItems];
        let delegate: Obj = msg_send![self.entry, target];
        let add_item = |title: &str, tag: isize| {
            let item: Obj = msg_send![menu,addItemWithTitle:&*ns(title),action:sel!(act:),keyEquivalent:&*ns("")];
            let _: () = msg_send![item,setTarget:delegate];
            let _: () = msg_send![item,setTag:tag];
            let _: () = msg_send![item,setEnabled:Bool::from(tag>0)];
        };
        let separator = || {
            let sep: Obj = msg_send![class!(NSMenuItem), separatorItem];
            let _: () = msg_send![menu,addItem:sep];
        };
        let clip = |s: &str| s.chars().take(36).collect::<String>().replace(['\n', '\r'], " ");
        if let Some((input, seconds)) = self.input_router.current() {
            add_item(&format!("待分流 · {seconds} 秒　{}", clip(input)), 0);
            add_item("改当前任务", 810);
            add_item("排下一项", 811);
            add_item("只提问", 812);
            add_item("忽略这句", 813);
            separator();
        }
        if let Some(job) = &self.job {
            add_item(
                &format!(
                    "目标 v{}　{}",
                    job.cancel.revision(),
                    clip(job.goal.as_deref().and_then(|s| s.lines().last()).unwrap_or("桌面任务"))
                ),
                0,
            );
            add_item(
                &format!("{} 秒　{}", self.start.elapsed().as_secs(), clip(&text(self.status))),
                0,
            );
            add_item(if self.guided_paused() { "继续执行" } else { "暂停" }, 17);
            if self.terminal_review() {
                add_item("查看命令预览", 801)
            }
        } else if self.suspended.is_some() {
            if self.approval_pending() {
                add_item("查看待确认操作", 801)
            } else {
                add_item("继续执行", 17)
            }
        } else if self.last_action.is_some() && !text(self.status).is_empty() {
            add_item(&format!("上次任务 · {}", clip(&text(self.status))), 0);
        }
        if self.job.is_some() || self.suspended.is_some() || self.session.busy || self.conversation.session.busy {
            add_item("取消当前任务", 2);
        }
        if self.resume_voice.is_some() || self.playback.has_pending() {
            add_item("仅停止朗读", 806)
        }
        if self.session.has_queued() {
            separator();
            add_item(
                if self.session.queue_held {
                    "继续队列"
                } else {
                    "暂停队列"
                },
                807,
            );
            for (i, label) in self.session.queued_items().enumerate() {
                add_item(&format!("{}. {}", i + 1, clip(label)), 0);
                if i > 0 {
                    add_item("　移到队首", 850 + i as isize);
                }
                add_item("　移除", 830 + i as isize);
            }
        }
        separator();
        add_item("打开任务面板　⌃⇧空格", 801);
        add_item("切换到悬浮条", 802);
        add_item("仅菜单栏", 12);
        add_item(if pinned() { "取消窗口置顶" } else { "窗口置顶" }, 803);
        separator();
        add_item("设置…", 804);
        add_item("关于 Oriwake", 805);
        add_item("退出 Oriwake", 11);
    }
    pub(super) unsafe fn show_window(&mut self, surface: Surface) {
        if self.island.state != Surface::Config && !self.demo.active {
            self.switch_surface(surface);
        }
        island::restore_hidden_window(self.w, self.island.state);
        let _: () = msg_send![self.w,makeKeyAndOrderFront:NIL];
        let app: Obj = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app,activateIgnoringOtherApps:Bool::YES];
    }
    pub(super) unsafe fn task_command(&mut self, tag: isize) {
        match tag {
            801 | 802 => self.show_window(if tag == 801 { Surface::Chat } else { Surface::Mini }),
            803 => {
                let enabled = !pinned();
                apply_level(self.w, enabled);
                let _: () = msg_send![self.settings.pin,setState:enabled as isize];
                let _: () = msg_send![defaults(),setBool:Bool::from(enabled),forKey:&*ns("oriwakePinned")];
            }
            804 => {
                self.show_window(Surface::Chat);
                self.handle(3)
            }
            805 => {
                let app: Obj = msg_send![class!(NSApplication), sharedApplication];
                let opts: Obj = msg_send![class!(NSMutableDictionary), dictionary];
                let credits: Allocated<AnyObject> = msg_send![class!(NSAttributedString), alloc];
                let credits: Retained<AnyObject> =
                    msg_send![credits,initWithString:&*ns("哦咦，醒醒！\n随时改口，接着做。")];
                let _: () = msg_send![opts,setObject:&*credits,forKey:&*ns("Credits")];
                let _: () = msg_send![app,activateIgnoringOtherApps:Bool::YES];
                let _: () = msg_send![app,orderFrontStandardAboutPanelWithOptions:opts];
            }
            806 => self.interrupt_playback(),
            807 => self.session.queue_held = !self.session.queue_held,
            810..=813 => self.choose_route(
                [Decision::Steer, Decision::Queue, Decision::Ask, Decision::Ignore][(tag - 810) as usize],
            ),
            830..=845 => self.session.edit_queue((tag - 830) as usize, false),
            850..=865 => self.session.edit_queue((tag - 850) as usize, true),
            _ => {}
        }
    }
}
