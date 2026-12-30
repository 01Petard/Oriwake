// [INPUT]: App状态与屏幕可用区域。
// [OUTPUT]: 切换面板、更新音量并导出预览。
// [POS]: 由 native/island.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
    pub(super) fn surface_view(&self, mode: Surface) -> Obj {
        match mode {
            Surface::Config => self.settings.view,
            Surface::Chat => self.island.chat,
            Surface::Mini => self.island.mini,
        }
    }
    pub(super) unsafe fn draw_transition(&mut self, t: f64) {
        let Some(m) = self.island.transition else {
            return;
        };
        let frame = m.frame(t);
        let incoming = self.surface_view(m.new);
        let outgoing = self.surface_view(m.old);
        let shell = self.island.shell;
        if t >= 1. {
            hide(outgoing, true);
            hide(shell, true);
            for view in [incoming, outgoing] {
                let _: () = msg_send![view,setFrameOrigin:NSPoint::new(0.,0.)];
                let _: () = msg_send![view,setAlphaValue:1f64];
            }
            self.island.transition = None;
        } else {
            let blend = ease((t - 0.16) / 0.62);
            let color = |s| {
                if s == Surface::Mini { mini_fill() } else { paper() }
            };
            let fill: Obj = msg_send![color(m.old),blendedColorWithFraction:blend,ofColor:color(m.new)];
            if !fill.is_null() {
                let _: () = msg_send![shell,setFillColor:fill];
            }
            let _: () = msg_send![shell,setFrame:rect(0.,0.,frame.size.width,frame.size.height)];
            let k = ((frame.size.height - MINI) / (CHAT - MINI)).clamp(0., 1.);
            let radius = MINI / 2. + (25. - MINI / 2.) * k;
            let _: () = msg_send![shell,setCornerRadius:radius];
            hide(shell, false);
            for (view, alpha, width) in [
                (outgoing, 1. - ease(t / 0.24), m.from.size.width),
                (incoming, ease((t - 0.53) / 0.47), m.to.size.width),
            ] {
                let _: () = msg_send![view,setFrameOrigin:NSPoint::new((frame.size.width-width)/2.,0.)];
                let _: () = msg_send![view,setAlphaValue:alpha];
            }
        }
        let _: () = msg_send![self.w,setFrame:frame,display:Bool::YES];
        let _: () = msg_send![self.w, invalidateShadow];
    }
    pub(in crate::native) unsafe fn finish_transition(&mut self) {
        self.draw_transition(1.)
    }
    pub(in crate::native) unsafe fn switch_surface(&mut self, to: Surface) {
        self.archive.close();
        self.finish_transition();
        let from = self.island.state;
        if from == to {
            return;
        }
        let _: Bool = msg_send![self.w,makeFirstResponder:NIL];
        self.island.state = to;
        self.compact = to == Surface::Mini;
        let old: NSRect = msg_send![self.w, frame];
        let screen: Obj = msg_send![self.w, screen];
        let available = if screen.is_null() {
            visible()
        } else {
            msg_send![screen, visibleFrame]
        };
        let frame = target(old, available, to);
        let reduced: Bool = msg_send![msg_send_workspace(), accessibilityDisplayShouldReduceMotion];
        let shown: Bool = msg_send![self.w, isVisible];
        let animate = shown.as_bool() && !self.headless && !reduced.as_bool();
        if to != Surface::Config {
            let root = if self.compact {
                self.island.mini
            } else {
                self.island.chat
            };
            let _: () = msg_send![root,addSubview:self.entry];
            let f = if self.compact {
                rect(48., 17., 152., 16.)
            } else {
                rect(36., 74., 462., 25.)
            };
            let _: () = msg_send![self.entry,setFrame:f];
            typeface(self.entry, if self.compact { 11.5 } else { 15. }, 0.);
            let appearance: Obj = msg_send![class!(NSAppearance),appearanceNamed:&*ns("NSAppearanceNameDarkAqua")];
            let _: () = msg_send![self.entry,setAppearance:if self.compact{appearance}else{NIL}];
            tint(self.entry, if self.compact { rgb(244, 248, 255) } else { ink() });
            let attrs: Obj = msg_send![class!(NSMutableDictionary), dictionary];
            let _: () =
                msg_send![attrs,setObject:if self.compact{rgb(202,213,239)}else{muted()},forKey:&*ns("NSColor")];
            let font: Obj = msg_send![self.entry, font];
            let _: () = msg_send![attrs,setObject:font,forKey:&*ns("NSFont")];
            let a: Allocated<AnyObject> = msg_send![class!(NSAttributedString), alloc];
            let a: Retained<AnyObject> = msg_send![a,initWithString:&*ns(if self.compact{"输入指令或点按麦克风"}else{"输入消息或桌面指令…"}),attributes:attrs];
            let _: () = msg_send![self.entry,setPlaceholderAttributedString:&*a];
        }
        hide(self.surface_view(to), false);
        self.island.transition = Some(Transition {
            start: Instant::now(),
            from: old,
            to: frame,
            old: from,
            new: to,
        });
        if animate {
            self.draw_transition(0.);
            let start = self.island.transition.unwrap().start;
            let block = RcBlock::new(move |timer: Obj| {
                dispatch(|a| {
                    if a.island.transition.is_some_and(|m| m.start == start) {
                        a.draw_transition(start.elapsed().as_secs_f64() / 0.225);
                    }
                    if a.island.transition.is_none_or(|m| m.start != start) {
                        let _: () = msg_send![timer, invalidate];
                    }
                })
            });
            let _: Obj =
                msg_send![class!(NSTimer),scheduledTimerWithTimeInterval:1.0f64/60.,repeats:Bool::YES,block:&*block];
        } else {
            self.finish_transition()
        }
        if to != Surface::Config {
            let _: Bool = msg_send![self.w,makeFirstResponder:self.entry];
            let editor: Obj = msg_send![self.entry, currentEditor];
            if !editor.is_null() {
                let _: () = msg_send![editor,moveToEndOfDocument:NIL];
            }
        }
        self.refresh_surface();
    }
    pub(in crate::native) unsafe fn toggle_compact(&mut self) {
        if self.island.state == Surface::Config {
            return;
        }
        if !self.compact && self.demo.active {
            return set(self.status, "请先退出练习");
        }
        self.switch_surface(if self.compact { Surface::Chat } else { Surface::Mini });
    }
    pub(in crate::native) unsafe fn refresh_surface(&mut self) {
        if self.island.state == Surface::Config {
            return;
        }
        let idle = self.job.is_none() && self.suspended.is_none();
        let busy = !idle
            || self.session.busy
            || self.conversation.session.busy
            || self.resume_voice.is_some()
            || self.mic_on
            || self.video.is_some()
            || self.query.is_some();
        let empty: usize = msg_send![msg_send_string(self.log), length];
        let landing = empty == 0 && !self.demo.active && idle;
        let stopping = !idle
            || self.session.busy
            || self.conversation.session.busy
            || self.resume_voice.is_some()
            || self.query.is_some()
            || self.video.is_some()
            || self.capture.is_requested();
        self.refresh_options(stopping);
        // A drafted follow-up needs a visible send action even during work.
        // The compact bar retains its dedicated stop control.
        let stop_button = stopping && text(self.entry).trim().is_empty();
        let ui = &mut self.island;
        hide(ui.welcome, !landing || self.access.visible);
        hide(ui.scroll, landing || self.access.visible);
        if ui.last_stopping != Some(stop_button) {
            ui.last_stopping = Some(stop_button);
            let (symbol, title, tag, pt) = if stop_button {
                ("stop.fill", "停止", 2isize, 14.)
            } else {
                ("arrow.up", "发送", 1isize, 17.)
            };
            let _: () = msg_send![ui.send,setTag:tag];
            let fill = if stop_button { rgb(203, 56, 66) } else { accent() };
            let _: () = msg_send![ui.send_bg,setFillColor:fill];
            glyph(ui.send, symbol, title, pt, rgb(255, 255, 255));
        }
        let enabled: Bool = msg_send![self.confirm, isEnabled];
        let holder: Obj = msg_send![self.confirm, superview];
        hide(holder, !enabled.as_bool());

        hide(self.status, false);
        let _: () =
            msg_send![self.status,setFrame:if enabled.as_bool(){rect(24.,120.,360.,20.)}else{rect(24.,120.,487.,20.)}];
        let icons = (self.mic_on, self.resume_voice.is_some(), self.video.is_some());
        if ui.last_icons != Some(icons) {
            ui.last_icons = Some(icons);
            let mic = if self.resume_voice.is_some() {
                ("stop.fill", "打断")
            } else if self.mic_on {
                ("waveform", "正在听写，点击关闭麦克风")
            } else {
                ("mic.fill", "语音")
            };
            hide(self.listen_button, false);
            glyph(
                self.listen_button,
                mic.0,
                mic.1,
                16.,
                if self.mic_on { rgb(73, 118, 232) } else { ink() },
            );
            let live = self.mic_on || self.resume_voice.is_some();
            glyph(
                ui.mini_mic,
                mic.0,
                mic.1,
                11.5,
                if live { rgb(255, 255, 255) } else { rgb(13, 18, 36) },
            );
            let _: () = msg_send![
                ui.mini_mic_bg,
                setFillColor: if live {
                    rgb(58, 132, 255)
                } else {
                    rgb(244, 247, 255)
                }
            ];
            paint_wave(&ui.bars, self.mic_on);
        }
        if self.video.is_some()
            && let Some(tip) = video::tooltip()
        {
            let _: () = msg_send![ui.send,setToolTip:&*ns(&tip)];
        }
        if self.compact {
            hide(ui.mini_stop, !busy);
            hide(ui.mini_hint, busy);
            let hint = if self.job.is_some() && !self.task_activity.is_empty() {
                let mode = if self.conversation.session.busy {
                    "正在回答"
                } else if self.mic_on {
                    "正在听"
                } else {
                    "可继续输入"
                };
                format!("{mode} · {}", self.task_activity)
            } else if self.conversation.session.busy {
                "正在回答 · 可继续输入".into()
            } else if busy
                || text(self.status).contains("失败")
                || text(self.status).contains("权限")
                || text(self.status).contains("请")
            {
                text(self.status)
            } else {
                self.profile.model.clone()
            };
            set(ui.mini_status, &hint);
            tint(
                ui.mini_status,
                if busy { rgb(126, 218, 250) } else { rgb(171, 188, 222) },
            );
            let _: () = msg_send![ui.mini_status,setToolTip:&*ns(&hint)];
        }
    }
    // Any drag path (grip view or window background) settles into a saved spot.
    pub(in crate::native) unsafe fn track_position(&mut self) {
        if self.island.state != Surface::Mini || self.island.transition.is_some() {
            return;
        }
        let frame: NSRect = msg_send![self.w, frame];
        let ui = &mut self.island;
        if (frame.origin.x - ui.rest.0).abs() > 0.01 || (frame.origin.y - ui.rest.1).abs() > 0.01 {
            ui.rest = (frame.origin.x, frame.origin.y);
            ui.moved_at = Some(Instant::now());
        } else if ui.moved_at.is_some_and(|t| t.elapsed().as_millis() >= 450) {
            ui.moved_at = None;
            remember_origin(NSPoint::new(ui.rest.0, ui.rest.1));
        }
    }
    // Double-click on the bar re-docks it at the top centre of the screen.
    pub(in crate::native) unsafe fn dock_island(&mut self) {
        if self.island.state != Surface::Mini {
            return;
        }
        let p = dock_point(screen_rect(self.w), Surface::Mini.size());
        let _: () = msg_send![self.w, setFrameOrigin: p];
        self.island.rest = (p.x, p.y);
        self.island.moved_at = None;
        remember_origin(p);
    }
    pub(in crate::native) unsafe fn remember_position(&mut self) {
        if self.island.state != Surface::Mini {
            return;
        }
        let frame: NSRect = msg_send![self.w, frame];
        self.island.rest = (frame.origin.x, frame.origin.y);
        self.island.moved_at = None;
        remember_origin(frame.origin);
    }
    pub(in crate::native) unsafe fn meter_tick(&mut self) {
        if !self.compact {
            return;
        }
        let volume = self.voice.as_ref().map(|v| v.level()).unwrap_or(0.);
        let ui = &mut self.island;
        let old = ui.meter;
        ui.meter = volume.max(old * 0.80);
        if ui.meter < 0.01 && old < 0.01 {
            return;
        }
        let t = ui.activity.elapsed().as_secs_f64();
        for (i, &bar) in ui.bars.iter().enumerate() {
            let base = BAR_HEIGHTS[i];
            let h = base + (23. - base) * ui.meter * (0.65 + 0.35 * (t * 17. + i as f64 * 1.7).sin());
            let _: () = msg_send![
                bar,
                setFrame: rect(
                    BAR_X + i as f64 * (BAR_W + BAR_GAP),
                    MINI / 2. - h / 2.,
                    BAR_W,
                    h
                )
            ];
        }
    }
}
#[repr(C)]
pub struct CGColor {
    _private: (),
}
unsafe impl objc2::encode::RefEncode for CGColor {
    const ENCODING_REF: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColor", &[]));
}
pub(super) unsafe fn msg_send_workspace() -> Obj {
    msg_send![class!(NSWorkspace), sharedWorkspace]
}
pub(super) unsafe fn msg_send_string(v: Obj) -> Obj {
    msg_send![v, string]
}

// Render only the app's synthetic demo views, never desktop pixels.
pub(super) unsafe fn export(v: Obj, path: &str) {
    let _: () = msg_send![v, layoutSubtreeIfNeeded];
    let bounds: NSRect = msg_send![v, bounds];
    let bitmap: Obj = msg_send![v,bitmapImageRepForCachingDisplayInRect:bounds];
    assert!(!bitmap.is_null());
    let _: () = msg_send![v,cacheDisplayInRect:bounds,toBitmapImageRep:bitmap];
    let options: Obj = msg_send![class!(NSDictionary), dictionary];
    let data: Obj = msg_send![bitmap,representationUsingType:4usize,properties:options];
    let ok: Bool = msg_send![data,writeToFile:&*ns(path),atomically:Bool::YES];
    assert!(ok.as_bool());
}
impl App {
    pub(in crate::native) unsafe fn preview_surfaces(&mut self, dir: &str) {
        // 预览使用内存历史库，保留写入以验证会话恢复。
        self.headless = false;
        self.profile = Profile::preset(3);
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/chat.png"));
        self.add("你", "你好");
        self.add("WaLi", "你好，我是 WaLi。可以直接让我打开应用、操作窗口，或者提问。");
        let model = self.profile.model.clone();
        self.transcript.borrow_mut().finish_local(&model, 0.02);
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/greeting.png"));
        self.handle(9);
        set(self.status, "");
        self.refresh_surface();
        let message = "打开一个新的 Excel，做一个漂亮的图表，比如 smart 电车的内容。";
        self.add("你", message);
        self.begin_job();

        self.refresh_surface();
        set(self.status, "正在打开 Microsoft Excel…");
        self.transcript.borrow().preview_hover(message, true);
        export(self.island.chat, &format!("{dir}/hover.png"));
        self.transcript.borrow().preview_hover(message, false);
        let stop_tag: isize = msg_send![self.island.send, tag];
        assert_eq!(stop_tag, 2);
        self.handle(stop_tag);
        self.refresh_surface();
        assert!(self.job.is_none());
        let send_tag: isize = msg_send![self.island.send, tag];
        assert_eq!(send_tag, 1);
        self.handle(9);
        set(self.status, "");
        self.add("你", "打开浏览器搜索小傅哥");
        self.begin_job();
        for tool in ["browser_search", "web_search"] {
            self.add("智能体 · 调用", &format!("{tool} {{}}"));
            self.add("智能体 · 结果", "搜索完成");
        }
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/running.png"));
        self.job = None;
        self.duplex.set_task(false);
        self.add("WaLi", "已在默认浏览器打开搜索「小傅哥」的结果页面。");
        self.transcript
            .borrow_mut()
            .finish_answer("deepseek-flash", 5300, 130, 1.4);
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/steps.png"));
        self.session.remember("打开浏览器搜索小傅哥", "已完成搜索");
        self.remember_item(Item::Usage("deepseek-flash".into(), 5300, 130, 1.4));
        self.handle(50);
        assert!(self.archive.visible);
        export(self.island.chat, &format!("{dir}/history.png"));
        self.handle(70);
        export(self.island.chat, &format!("{dir}/manage.png"));
        self.handle(56);
        self.handle(60);
        assert!(!self.archive.visible && self.session.recent(1).contains("已完成搜索"));
        self.handle(50);
        self.handle(61);
        assert!(self.session.recent(1).is_empty() && self.job.is_none());
        self.handle(9);
        set(self.status, "");
        self.show_access(None);
        export(self.island.chat, &format!("{dir}/access.png"));
        video::check_encoding(&format!("{dir}/access.png"));
        self.close_access();
        self.switch_surface(Surface::Config);
        self.settings.example(false);
        self.settings.show_voice_mode(false);
        export(self.settings.view, &format!("{dir}/settings.png"));
        self.settings.show_voice_mode(true);
        export(self.settings.view, &format!("{dir}/doubao.png"));
        self.settings.show_voice_mode(false);
        self.settings.example(true);
        export(self.settings.view, &format!("{dir}/models.png"));
        self.settings.show_tab(1);
        self.access.recheck();
        if let Some(s) = self.access.probe() {
            self.settings.apply_access(&s);
        }
        export(self.settings.view, &format!("{dir}/auth.png"));
        self.settings.show_tab(0);
        self.switch_surface(Surface::Mini);
        export(self.island.mini, &format!("{dir}/voice.png"));
        self.switch_surface(Surface::Chat);
        self.toggle_demo(true);
        export(self.island.chat, &format!("{dir}/demo.png"));
        self.toggle_demo(false);
        set(self.status, "");
        self.add(
            "你",
            "打开电脑浏览器，搜索小富哥技术博客，把相关的内容整理放到桌面，用 MD 文档保存",
        );
        self.add("智能体 · 调用", r#"browser_search {"query":"小富哥技术博客"}"#);
        self.add("智能体 · 结果", "已在默认浏览器打开百度搜索「小富哥技术博客」的页面");
        self.add("智能体 · 调用", r#"web_search {"query":"小傅哥 bugstack 博客"}"#);
        self.add(
            "智能体 · 结果",
            "关键词「小傅哥 bugstack」的搜索结果：1. 小傅哥 bugstack 虫洞栈…",
        );
        self.add(
            "智能体 · 调用",
            r#"read_page {"url":"https://bugstack.cn/md/about/me/about-me.html"}"#,
        );
        self.add(
            "智能体 · 结果",
            "工具执行失败：页面不可用（HTTP 404），请换搜索结果中的其他链接或该站首页",
        );
        self.add(
            "智能体 · 调用",
            r##"write_desktop_file {"title":"小傅哥技术博客","content":"# 小傅哥技术博客…","ext":"md"}"##,
        );
        self.add("智能体 · 结果", "已保存到桌面：小傅哥技术博客.md，并用文本编辑打开");
        self.add(
            "WaLi",
            "已整理并保存到桌面 **小傅哥技术博客.md**。\n\n## 整理内容\n- 博主：小傅哥（bugstack 虫洞栈）\n- 博客：bugstack.cn，覆盖 Java、面经、源码与编程路书\n- 代表作：手写 Spring、重学 Java 设计模式\n\n> 来源：bugstack.cn",
        );
        self.transcript
            .borrow_mut()
            .finish_answer("deepseek-flash", 1860, 420, 863.0);
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/dialogue.png"));
        let scroll = self.transcript.borrow().scroll;
        let clip: Obj = msg_send![scroll, contentView];
        let _: () = msg_send![clip, scrollToPoint: NSPoint::new(0., 0.)];
        let _: () = msg_send![scroll, reflectScrolledClipView: clip];
        export(self.island.chat, &format!("{dir}/dialogue_top.png"));
    }
}
#[test]
pub(super) fn anchor_preserved() {
    let screen = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1440., 900.));
    let from = NSRect::new(NSPoint::new(452., 55.), NSSize::new(WIDTH, CHAT));
    let compact = target(from, screen, Surface::Mini);
    assert_eq!(compact.origin.y, from.origin.y);
    assert_eq!(target(compact, screen, Surface::Chat), from);
    let edge = NSRect::new(NSPoint::new(1008., 795.), NSSize::new(MW, MINI));
    let config = target(edge, screen, Surface::Config);
    assert!(config.origin.y + CONFIG <= 900. && config.origin.x + WIDTH <= 1440.);
}

#[test]
pub(super) fn docked_bar_opens_downward_and_returns() {
    let screen = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1440., 875.));
    let d = dock_point(screen, Surface::Mini.size());
    assert_eq!(d.x, (1440. - MW) / 2.);
    assert_eq!(d.y + MINI, 875. - DOCK_GAP);
    let mini = NSRect::new(d, NSSize::new(MW, MINI));
    let chat = target(mini, screen, Surface::Chat);
    assert_eq!(chat.origin.y + CHAT, 875. - DOCK_GAP);
    assert_eq!(chat.origin.x + WIDTH / 2., 720.);
    assert_eq!(target(chat, screen, Surface::Mini), mini);
}

#[test]
pub(super) fn drag_stays_on_screen() {
    let screen = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1440., 875.));
    let top_left = clamp_origin(NSPoint::new(-200., 5000.), Surface::Mini.size(), screen, 0.);
    assert_eq!(top_left.x, 0.);
    assert_eq!(top_left.y, 875. - MINI);
    let moved = clamp_origin(NSPoint::new(1200., 300.), Surface::Mini.size(), screen, 0.);
    assert_eq!(moved.x, 1440. - MW);
    assert_eq!(moved.y, 300.);
    assert_eq!(
        target(NSRect::new(moved, NSSize::new(MW, MINI)), screen, Surface::Chat)
            .origin
            .y,
        300.
    );
}

#[test]
pub(super) fn transition_stays_centered() {
    let from = NSRect::new(NSPoint::new(500. - CONFIG_W / 2., 50.), NSSize::new(CONFIG_W, CONFIG));
    let to = NSRect::new(NSPoint::new(500. - MW / 2., 50.), NSSize::new(MW, MINI));
    let m = Transition {
        start: Instant::now(),
        from,
        to,
        old: Surface::Config,
        new: Surface::Mini,
    };
    assert_eq!(m.frame(0.), from);
    assert_eq!(m.frame(1.), to);
    for i in 0..=50 {
        let f = m.frame(i as f64 / 50.);
        assert!((f.origin.x + f.size.width / 2. - 500.).abs() <= 1.);
        assert_eq!(f.origin.y, 50.);
        assert!((MINI..=CONFIG).contains(&f.size.height));
    }
}
