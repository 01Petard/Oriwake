// All primary surfaces share one key panel and one draft text field.
use super::*;
pub const WIDTH: f64 = 536.;
pub const CHAT: f64 = 462.;
pub const CONFIG: f64 = 556.;
pub const MINI: f64 = 66.;
pub const MW: f64 = 430.;
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Surface {
    Chat,
    Config,
    Mini,
}
impl Surface {
    pub fn size(self) -> (f64, f64) {
        match self {
            Self::Chat => (WIDTH, CHAT),
            Self::Config => (WIDTH, CONFIG),
            Self::Mini => (MW, MINI),
        }
    }
}
unsafe extern "C-unwind" fn hover(_: &AnyObject, _: Sel, event: Obj) {
    let tracking: Obj = msg_send![event, trackingArea];
    if tracking.is_null() {
        return;
    }
    let data: Obj = msg_send![tracking, userInfo];
    let reference: Obj = msg_send![data,objectForKey:&*ns("button")];
    if reference.is_null() {
        return;
    }
    let v: Obj = msg_send![reference, nonretainedObjectValue];
    let ty: usize = msg_send![event, type];
    let enabled: Bool = msg_send![v, isEnabled];
    let layer: Obj = msg_send![v, layer];
    let col: Obj = msg_send![class!(NSColor),colorWithSRGBRed:0.5f64,green:0.51f64,blue:0.56f64,alpha:if ty==8 && enabled.as_bool(){0.14f64}else{0.0f64}];
    let cg: Obj = msg_send![col, CGColor];
    let _: () = msg_send![layer,setBackgroundColor:cg];
}
pub unsafe fn register_hover(b: &mut ClassBuilder) {
    b.add_method(
        sel!(mouseEntered:),
        hover as unsafe extern "C-unwind" fn(_, _, _),
    );
    b.add_method(
        sel!(mouseExited:),
        hover as unsafe extern "C-unwind" fn(_, _, _),
    );
}
unsafe fn track(v: Obj, d: Obj, f: NSRect) {
    let _: () = msg_send![v,setWantsLayer:Bool::YES];
    let layer: Obj = msg_send![v, layer];
    let _: () = msg_send![layer,setCornerRadius:if f.size.width>150.{9f64}else{f.size.height/2.}];
    let reference: Obj = msg_send![class!(NSValue),valueWithNonretainedObject:v];
    let info: Obj =
        msg_send![class!(NSDictionary),dictionaryWithObject:reference,forKey:&*ns("button")];
    let a: Allocated<AnyObject> = msg_send![class!(NSTrackingArea), alloc];
    // EnteredAndExited | ActiveAlways | InVisibleRect.
    let a: Retained<AnyObject> =
        msg_send![a,initWithRect:NSRect::default(),options:0x281usize,owner:d,userInfo:info];
    let _: () = msg_send![v,addTrackingArea:&*a];
}
unsafe extern "C-unwind" fn can_key(_: &AnyObject, _: Sel) -> Bool {
    Bool::YES
}
pub unsafe fn window() -> Obj {
    let mut cls = ClassBuilder::new(c"WaliIslandPanel", class!(NSPanel)).unwrap();
    cls.add_method(
        sel!(canBecomeKeyWindow),
        can_key as unsafe extern "C-unwind" fn(_, _) -> _,
    );
    let cls = cls.register();
    let a: Allocated<AnyObject> = msg_send![cls, alloc];
    let s = visible();
    let frame = rect(
        s.origin.x + (s.size.width - WIDTH) * 0.5,
        s.origin.y + (s.size.height - CHAT).clamp(0., 52.),
        WIDTH,
        CHAT,
    );
    let w: Retained<AnyObject> =
        msg_send![a,initWithContentRect:frame,styleMask:0usize,backing:2usize,defer:Bool::NO];
    let w = Retained::into_raw(w);
    let _: () = msg_send![w,setTitle:&*ns("WaLi-Skydive")];
    let _: () = msg_send![w,setHidesOnDeactivate:Bool::NO];
    let _: () = msg_send![w,setFloatingPanel:Bool::YES];
    let _: () = msg_send![w,setHasShadow:Bool::YES];
    let _: () = msg_send![w,setMovableByWindowBackground:Bool::YES];
    let _: () = msg_send![w,setLevel:4isize];
    let _: () = msg_send![w,setCollectionBehavior:257usize];
    let _: () = msg_send![w,setOpaque:Bool::NO];
    let clear: Obj = msg_send![class!(NSColor), clearColor];
    let _: () = msg_send![w,setBackgroundColor:clear];
    w
}
unsafe fn visible() -> NSRect {
    let s: Obj = msg_send![class!(NSScreen), mainScreen];
    msg_send![s, visibleFrame]
}
pub fn target(from: NSRect, available: NSRect, state: Surface) -> NSRect {
    let (w, h) = state.size();
    let x = (from.origin.x + (from.size.width - w) * 0.5).clamp(
        available.origin.x,
        available.origin.x + (available.size.width - w).max(0.),
    );
    let y = from.origin.y.clamp(
        available.origin.y,
        available.origin.y + (available.size.height - h).max(0.),
    );
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
pub unsafe fn hide(v: Obj, hidden: bool) {
    let _: () = msg_send![v,setHidden:Bool::new(hidden)];
}
pub unsafe fn group(parent: Obj, f: NSRect) -> Obj {
    let v: Retained<AnyObject> = msg_send![class!(NSView), new];
    add(parent, Retained::as_ptr(&v) as Obj, f)
}
pub unsafe fn rgb(r: u8, g: u8, b: u8) -> Obj {
    msg_send![class!(NSColor),colorWithSRGBRed:r as f64/255.,green:g as f64/255.,blue:b as f64/255.,alpha:1f64]
}
pub unsafe fn ink() -> Obj {
    msg_send![class!(NSColor), labelColor]
}
pub unsafe fn muted() -> Obj {
    msg_send![class!(NSColor), secondaryLabelColor]
}
pub unsafe fn paper() -> Obj {
    msg_send![class!(NSColor), textBackgroundColor]
}
pub unsafe fn wash() -> Obj {
    msg_send![class!(NSColor), windowBackgroundColor]
}
pub unsafe fn line() -> Obj {
    msg_send![class!(NSColor), separatorColor]
}
pub unsafe fn card(w: Obj, f: NSRect, color: Obj, r: f64, border: bool) -> Obj {
    let b: Retained<AnyObject> = msg_send![class!(NSBox), new];
    let b = add(w, Retained::as_ptr(&b) as Obj, f);
    let _: () = msg_send![b,setBoxType:4usize];
    let _: () = msg_send![b,setTitlePosition:0usize];
    let _: () = msg_send![b,setCornerRadius:r];
    let _: () = msg_send![b,setFillColor:color];
    let _: () = msg_send![b,setBorderColor:line()];
    let _: () = msg_send![b,setBorderWidth:if border{0.65f64}else{0f64}];
    b
}
pub unsafe fn base(w: Obj, state: Surface) -> Obj {
    let (wid, h) = state.size();
    let v = group(w, rect(0., 0., wid, h));
    let mini = state == Surface::Mini;
    card(
        v,
        rect(0., 0., wid, h),
        if mini { rgb(26, 26, 29) } else { paper() },
        if mini { h / 2. } else { 25. },
        true,
    );
    v
}
pub unsafe fn typeface(v: Obj, pt: f64, weight: f64) {
    let font: Obj = msg_send![class!(NSFont),systemFontOfSize:pt,weight:weight];
    let _: () = msg_send![v,setFont:font];
}
pub unsafe fn center(v: Obj) {
    let _: () = msg_send![v,setAlignment:1isize];
}
pub unsafe fn tint(v: Obj, color: Obj) {
    let _: () = msg_send![v,setTextColor:color];
}
pub unsafe fn flat(w: Obj, d: Obj, title: &str, tag: isize, f: NSRect) -> Obj {
    let v = button(w, d, title, tag, f);
    let _: () = msg_send![v,setBordered:Bool::NO];
    let _: () = msg_send![v,setFocusRingType:1usize];
    let _: () = msg_send![v,setAccessibilityLabel:&*ns(title)];
    typeface(v, 13., 0.23);
    let _: () = msg_send![v,setContentTintColor:ink()];
    track(v, d, f);
    v
}
pub unsafe fn pill(w: Obj, d: Obj, title: &str, tag: isize, f: NSRect, primary: bool) -> Obj {
    let g = group(w, f);
    let f = rect(0., 0., f.size.width, f.size.height);
    card(
        g,
        f,
        if primary { ink() } else { paper() },
        f.size.height / 2.,
        !primary,
    );
    let v = flat(g, d, title, tag, f);
    let _: () = msg_send![v,setContentTintColor:if primary{paper()}else{ink()}];
    v
}
pub unsafe fn glyph(v: Obj, name: &str, title: &str, pt: f64, color: Obj) {
    let image: Obj = msg_send![class!(NSImage),imageWithSystemSymbolName:&*ns(name),accessibilityDescription:&*ns(title)];
    if !image.is_null() {
        let cfg: Obj = msg_send![class!(NSImageSymbolConfiguration),configurationWithPointSize:pt,weight:0.20f64];
        let img: Obj = msg_send![image,imageWithSymbolConfiguration:cfg];
        let _: () = msg_send![v,setImage:img];
        let _: () = msg_send![v,setImagePosition:1usize];
    }
    let _: () = msg_send![v,setContentTintColor:color];
    let _: () = msg_send![v,setToolTip:&*ns(title)];
    let _: () = msg_send![v,setAccessibilityLabel:&*ns(title)];
}
pub unsafe fn icon(w: Obj, d: Obj, title: &str, tag: isize, f: NSRect, name: &str) -> Obj {
    let v = flat(w, d, title, tag, f);
    glyph(v, name, title, 16., ink());
    v
}
pub unsafe fn plain(w: Obj, title: &str, hint: &str, f: NSRect, secure: bool) -> Obj {
    let v = field(w, secure, hint, f);
    let _: () = msg_send![v,setBezeled:Bool::NO];
    let _: () = msg_send![v,setBordered:Bool::NO];
    let _: () = msg_send![v,setDrawsBackground:Bool::NO];
    let _: () = msg_send![v,setFocusRingType:1usize];
    let _: () = msg_send![v,setUsesSingleLineMode:Bool::YES];
    let _: () = msg_send![v,setAccessibilityLabel:&*ns(title)];
    typeface(v, 14., 0.);
    v
}
pub unsafe fn wave(w: Obj, x: f64, y: f64, scale: f64) -> Vec<Obj> {
    [7., 14., 24., 15., 31., 40., 25., 17., 28., 18., 9.]
        .into_iter()
        .enumerate()
        .map(|(i, h)| {
            let t = i as f64 / 10.;
            let col = rgb((60. + 142. * t) as u8, (159. - 73. * t) as u8, 249);
            card(
                w,
                rect(
                    x + i as f64 * 6.2 * scale,
                    y - h * scale / 2.,
                    4. * scale,
                    h * scale,
                ),
                col,
                2. * scale,
                false,
            )
        })
        .collect()
}
#[derive(Clone, Copy)]
pub struct Transition {
    start: Instant,
    from: NSRect,
    to: NSRect,
    old: Surface,
    new: Surface,
}
fn ease(t: f64) -> f64 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}
impl Transition {
    fn frame(&self, t: f64) -> NSRect {
        let p = ease(t / 0.86);
        let lerp = |a: f64, b: f64| (a + (b - a) * p).round();
        NSRect::new(
            NSPoint::new(
                lerp(self.from.origin.x, self.to.origin.x),
                lerp(self.from.origin.y, self.to.origin.y),
            ),
            NSSize::new(
                lerp(self.from.size.width, self.to.size.width),
                lerp(self.from.size.height, self.to.size.height),
            ),
        )
    }
}
pub struct Island {
    pub shell: Obj,
    pub transition: Option<Transition>,
    pub chat: Obj,
    pub mini: Obj,
    pub state: Surface,
    pub back: Surface,
    pub welcome: Obj,
    pub scroll: Obj,
    pub model: Obj,
    pub tray: Obj,
    pub mini_mic: Obj,
    pub mini_status: Obj,
    pub mini_stop: Obj,
    pub bars: Vec<Obj>,
    pub stop: Obj,
    pub mini_hint: Obj,
    pub meter: f64,
    pub activity: Instant,
    pub last_icons: Option<(bool, bool, bool)>,
    pub last_title: String,
}
impl App {
    fn surface_view(&self, mode: Surface) -> Obj {
        match mode {
            Surface::Config => self.settings.view,
            Surface::Chat => self.island.chat,
            Surface::Mini => self.island.mini,
        }
    }
    unsafe fn draw_transition(&mut self, t: f64) {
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
                if s == Surface::Mini {
                    rgb(26, 26, 29)
                } else {
                    paper()
                }
            };
            let fill: Obj =
                msg_send![color(m.old),blendedColorWithFraction:blend,ofColor:color(m.new)];
            if !fill.is_null() {
                let _: () = msg_send![shell,setFillColor:fill];
            }
            let _: () = msg_send![shell,setFrame:rect(0.,0.,frame.size.width,frame.size.height)];
            let radius = 25. + 8. * ((CHAT - frame.size.height) / (CHAT - MINI)).clamp(0., 1.);
            let _: () = msg_send![shell,setCornerRadius:radius];
            hide(shell, false);
            for (view, alpha, width) in [
                (outgoing, 1. - ease(t / 0.24), m.from.size.width),
                (incoming, ease((t - 0.53) / 0.47), m.to.size.width),
            ] {
                let _: () =
                    msg_send![view,setFrameOrigin:NSPoint::new((frame.size.width-width)/2.,0.)];
                let _: () = msg_send![view,setAlphaValue:alpha];
            }
        }
        let _: () = msg_send![self.w,setFrame:frame,display:Bool::YES];
        let _: () = msg_send![self.w, invalidateShadow];
    }
    pub(super) unsafe fn finish_transition(&mut self) {
        self.draw_transition(1.)
    }
    pub(super) unsafe fn switch_surface(&mut self, to: Surface) {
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
                rect(70., 25., 233., 25.)
            } else {
                rect(36., 74., 462., 25.)
            };
            let _: () = msg_send![self.entry,setFrame:f];
            let appearance: Obj =
                msg_send![class!(NSAppearance),appearanceNamed:&*ns("NSAppearanceNameDarkAqua")];
            let _: () = msg_send![self.entry,setAppearance:if self.compact{appearance}else{NIL}];
            tint(
                self.entry,
                if self.compact {
                    rgb(250, 250, 252)
                } else {
                    ink()
                },
            );
            let attrs: Obj = msg_send![class!(NSMutableDictionary), dictionary];
            let _: () = msg_send![attrs,setObject:if self.compact{rgb(202,202,212)}else{muted()},forKey:&*ns("NSColor")];
            let font: Obj = msg_send![self.entry, font];
            let _: () = msg_send![attrs,setObject:font,forKey:&*ns("NSFont")];
            let a: Allocated<AnyObject> = msg_send![class!(NSAttributedString), alloc];
            let a: Retained<AnyObject> = msg_send![a,initWithString:&*ns(if self.compact{"输入消息，或点击麦克风"}else{"输入消息或桌面指令…"}),attributes:attrs];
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
            let _: Obj = msg_send![class!(NSTimer),scheduledTimerWithTimeInterval:1.0f64/60.,repeats:Bool::YES,block:&*block];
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
    pub(super) unsafe fn toggle_compact(&mut self) {
        if self.island.state == Surface::Config {
            return;
        }
        if !self.compact && (self.job.is_some() || self.suspended.is_some() || self.demo.active) {
            return set(self.status, "请先结束当前任务或退出练习");
        }
        self.switch_surface(if self.compact {
            Surface::Chat
        } else {
            Surface::Mini
        });
    }
    pub(super) unsafe fn refresh_surface(&mut self) {
        if self.island.state == Surface::Config {
            return;
        }
        let idle = self.job.is_none() && self.suspended.is_none();
        let busy = !idle
            || self.session.busy
            || self.resume_voice.is_some()
            || self.mic_on
            || self.video.is_some()
            || self.query.is_some();
        let empty: usize = msg_send![msg_send_string(self.log), length];
        let landing = empty == 0 && !self.demo.active && idle;
        let ui = &mut self.island;
        hide(ui.welcome, !landing);
        hide(ui.scroll, landing);
        hide(ui.tray, idle);
        let enabled: Bool = msg_send![self.confirm, isEnabled];
        let holder: Obj = msg_send![self.confirm, superview];
        hide(holder, !enabled.as_bool());
        hide(ui.stop, !busy);
        hide(self.status, false);
        let _: () = msg_send![self.status,setFrame:if idle{rect(24.,120.,487.,20.)}else{rect(24.,120.,310.,20.)}];
        if ui.last_title != self.profile.model {
            ui.last_title = self.profile.model.clone();
            let _: () = msg_send![ui.model,setTitle:&*ns(&self.profile.model)];
            let _: () = msg_send![ui.model,setToolTip:&*ns(&self.profile.model)];
            let _: () = msg_send![ui.model, sizeToFit];
            let size: NSRect = msg_send![ui.model, frame];
            let _: () =
                msg_send![ui.model,setFrame:rect(22.,410.,(size.size.width+9.).min(318.),42.)];
        }
        let icons = (
            self.mic_on,
            self.resume_voice.is_some(),
            self.video.is_some(),
        );
        if ui.last_icons != Some(icons) {
            ui.last_icons = Some(icons);
            let mic = if self.resume_voice.is_some() {
                ("stop.fill", "打断")
            } else if self.mic_on {
                ("waveform", "正在听写，点击关闭麦克风")
            } else {
                ("mic.fill", "语音")
            };
            glyph(
                self.listen_button,
                mic.0,
                mic.1,
                16.,
                if self.mic_on {
                    rgb(73, 118, 232)
                } else {
                    ink()
                },
            );
            glyph(
                ui.mini_mic,
                mic.0,
                mic.1,
                17.,
                if self.mic_on {
                    rgb(73, 96, 215)
                } else {
                    rgb(25, 25, 28)
                },
            );
            glyph(
                self.video_button,
                "rectangle.dashed.badge.record",
                if self.video.is_some() {
                    "关闭感知"
                } else {
                    "屏幕感知"
                },
                15.,
                if self.video.is_some() {
                    rgb(50, 116, 240)
                } else {
                    ink()
                },
            );
        }
        if self.compact {
            hide(ui.mini_stop, !busy);
            hide(ui.mini_hint, busy);
            let hint = if busy
                || text(self.status).contains("失败")
                || text(self.status).contains("权限")
                || text(self.status).contains("请")
            {
                text(self.status)
            } else {
                self.profile.model.clone()
            };
            set(ui.mini_status, &hint);
            let _: () = msg_send![ui.mini_status,setToolTip:&*ns(&hint)];
        }
    }
    pub(super) unsafe fn meter_tick(&mut self) {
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
            let base = [7., 14., 24., 15., 31., 40., 25., 17., 28., 18., 9.][i] * 0.60;
            let h =
                base + (35. - base) * ui.meter * (0.65 + 0.35 * (t * 17. + i as f64 * 1.7).sin());
            let _: () = msg_send![bar,setFrame:rect(19.+i as f64*3.72,33.-h/2.,2.4,h)];
        }
    }
}
unsafe fn msg_send_workspace() -> Obj {
    msg_send![class!(NSWorkspace), sharedWorkspace]
}
unsafe fn msg_send_string(v: Obj) -> Obj {
    msg_send![v, string]
}

// Render only the app's synthetic demo views, never desktop pixels.
unsafe fn export(v: Obj, path: &str) {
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
    pub(super) unsafe fn preview_surfaces(&mut self, dir: &str) {
        self.headless = true;
        self.profile = Profile::preset(3);
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/chat.png"));
        self.switch_surface(Surface::Config);
        self.settings.example(false);
        export(self.settings.view, &format!("{dir}/settings.png"));
        self.settings.example(true);
        export(self.settings.view, &format!("{dir}/models.png"));
        self.switch_surface(Surface::Mini);
        export(self.island.mini, &format!("{dir}/voice.png"));
        self.switch_surface(Surface::Chat);
        self.toggle_demo(true);
        export(self.island.chat, &format!("{dir}/demo.png"));
        self.toggle_demo(false);
        set(self.status, "");
        self.add("你", "帮我把这周的待办按优先级排一下。");
        self.add(
            "WaLi",
            "先把待办发给我吧。你可以直接粘贴清单，也可以用语音告诉我哪些任务已经有截止时间。",
        );
        self.refresh_surface();
        export(self.island.chat, &format!("{dir}/dialogue.png"));
    }
}
#[test]
fn anchor_preserved() {
    let screen = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1440., 900.));
    let from = NSRect::new(NSPoint::new(452., 55.), NSSize::new(WIDTH, CHAT));
    let compact = target(from, screen, Surface::Mini);
    assert_eq!(compact.origin.y, from.origin.y);
    assert_eq!(target(compact, screen, Surface::Chat), from);
    let edge = NSRect::new(NSPoint::new(1008., 825.), NSSize::new(MW, MINI));
    let config = target(edge, screen, Surface::Config);
    assert!(config.origin.y + CONFIG <= 900. && config.origin.x + WIDTH <= 1440.);
}

#[test]
fn transition_stays_centered() {
    let from = NSRect::new(NSPoint::new(232., 50.), NSSize::new(WIDTH, CONFIG));
    let to = NSRect::new(NSPoint::new(285., 50.), NSSize::new(MW, MINI));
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
