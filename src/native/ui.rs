// AppKit views are retained by their parent windows. All UI pointers stay on the main thread.
use super::*;
pub unsafe fn screen_frame() -> NSRect {
    let screens: Obj = msg_send![class!(NSScreen), screens];
    let s: Obj = msg_send![screens, firstObject];
    msg_send![s, frame]
}
pub unsafe fn screen_height() -> f64 {
    screen_frame().size.height
}
pub(super) unsafe fn panel(frame: NSRect, style: usize, title: &str) -> Obj {
    let p: Allocated<AnyObject> = msg_send![class!(NSPanel), alloc];
    let p: Retained<AnyObject> =
        msg_send![p,initWithContentRect:frame,styleMask:style,backing:2usize,defer:Bool::NO];
    let p = Retained::into_raw(p);
    let _: () = msg_send![p,setReleasedWhenClosed:Bool::NO];
    let _: () = msg_send![p,setTitle:&*ns(title)];
    let _: () = msg_send![p,setHidesOnDeactivate:Bool::NO];
    let _: () = msg_send![p,setFloatingPanel:Bool::YES];
    let _: () = msg_send![p,setLevel:4isize];
    p
}
pub(super) unsafe fn add(p: Obj, v: Obj, f: NSRect) -> Obj {
    let _: () = msg_send![v,setFrame:f];
    let win: Bool = msg_send![p,isKindOfClass:class!(NSWindow)];
    let root: Obj = if win.as_bool() {
        msg_send![p, contentView]
    } else {
        p
    };
    let _: () = msg_send![root,addSubview:v];
    v
}
pub(super) unsafe fn label(p: Obj, s: &str, f: NSRect, size: f64, bold: bool) -> Obj {
    let v: Obj = msg_send![class!(NSTextField),labelWithString:&*ns(s)];
    let font: Obj =
        msg_send![class!(NSFont),systemFontOfSize:size,weight:if bold{0.3f64}else{0.0f64}];
    let _: () = msg_send![v,setFont:font];
    if !bold {
        let c: Obj = msg_send![class!(NSColor), secondaryLabelColor];
        let _: () = msg_send![v,setTextColor:c];
    }
    add(p, v, f)
}
pub(super) unsafe fn button(p: Obj, d: Obj, title: &str, tag: isize, f: NSRect) -> Obj {
    let b: Obj = msg_send![class!(NSButton),buttonWithTitle:&*ns(title),target:d,action:sel!(act:)];
    let _: () = msg_send![b,setTag:tag];
    add(p, b, f)
}
pub(super) unsafe fn field(p: Obj, secure: bool, hint: &str, f: NSRect) -> Obj {
    let c = if secure {
        class!(NSSecureTextField)
    } else {
        class!(NSTextField)
    };
    let t: Retained<AnyObject> = msg_send![c, new];
    let t = add(p, Retained::as_ptr(&t) as Obj, f);
    let _: () = msg_send![t,setPlaceholderString:&*ns(hint)];
    let _: () = msg_send![t,setBezelStyle:1usize];
    t
}
pub unsafe fn build() -> App {
    let mut b = ClassBuilder::new(c"WaliActions", class!(NSObject)).unwrap();
    b.add_method(sel!(act:), action as unsafe extern "C-unwind" fn(_, _, _));
    settings::register(&mut b);
    island::register_hover(&mut b);
    let c = b.register();
    let d: Retained<AnyObject> = msg_send![c, new];
    let d = Retained::into_raw(d);
    use island::*;
    let w = window();
    let shell = card(w, rect(0., 0., WIDTH, CHAT), paper(), 25., true);
    hide(shell, true);
    let chat = base(w, Surface::Chat);
    let mini = base(w, Surface::Mini);
    hide(mini, true);
    let profile = settings::load();
    let settings = settings::Settings::build(w, d, &profile);
    hide(settings.view, true);
    let model = flat(chat, d, "", 3, rect(16., 410., 235., 42.));
    let _: () = msg_send![model,setAlignment:0isize];
    typeface(model, 15., 0.38);
    glyph(model, "chevron.down", "切换模型", 11., ink());
    let _: () = msg_send![model,setImagePosition:3usize];
    let cell: Obj = msg_send![model, cell];
    let _: () = msg_send![cell,setLineBreakMode:4usize];
    icon(
        chat,
        d,
        "新对话",
        9,
        rect(362., 413., 38., 36.),
        "square.and.pencil",
    );
    icon(
        chat,
        d,
        "设置",
        3,
        rect(402., 413., 38., 36.),
        "slider.horizontal.3",
    );
    icon(
        chat,
        d,
        "收起",
        16,
        rect(442., 413., 38., 36.),
        "chevron.down",
    );
    icon(chat, d, "隐藏", 12, rect(482., 413., 36., 36.), "xmark");
    let welcome = group(chat, rect(0., 148., WIDTH, 250.));
    wave(welcome, 233., 190., 1.08);
    let t = label(
        welcome,
        "今天想做什么？",
        rect(0., 124., WIDTH, 40.),
        26.,
        true,
    );
    center(t);
    let t = label(
        welcome,
        "说出你的想法，或让我一起操作这台 Mac",
        rect(0., 96., WIDTH, 24.),
        14.,
        false,
    );
    center(t);
    pill(
        welcome,
        d,
        "试试桌面操作",
        14,
        rect(140., 32., 121., 36.),
        false,
    );
    pill(welcome, d, "连接模型", 3, rect(273., 32., 116., 36.), false);
    let scroll: Retained<AnyObject> = msg_send![class!(NSScrollView), new];
    let scroll = add(
        chat,
        Retained::as_ptr(&scroll) as Obj,
        rect(18., 153., 500., 248.),
    );
    let _: () = msg_send![scroll,setHasVerticalScroller:Bool::YES];
    let _: () = msg_send![scroll,setAutohidesScrollers:Bool::YES];
    let _: () = msg_send![scroll,setDrawsBackground:Bool::NO];
    let log: Allocated<AnyObject> = msg_send![class!(NSTextView), alloc];
    let log: Retained<AnyObject> = msg_send![log,initWithFrame:rect(0.,0.,488.,248.)];
    let log = Retained::as_ptr(&log) as Obj;
    let _: () = msg_send![log,setEditable:Bool::NO];
    let _: () = msg_send![log,setDrawsBackground:Bool::NO];
    let _: () = msg_send![log,setTextContainerInset:NSSize::new(6.,10.)];
    let _: () = msg_send![log,setVerticallyResizable:Bool::YES];
    let _: () = msg_send![log,setMaxSize:NSSize::new(500.,1e7)];
    let _: () = msg_send![scroll,setDocumentView:log];
    hide(scroll, true);
    let status = label(chat, "", rect(24., 120., 487., 20.), 12., false);
    let _: () = msg_send![status,setLineBreakMode:4usize];
    let tray = group(chat, rect(336., 115., 184., 32.));
    let yield_button = flat(tray, d, "暂停", 17, rect(0., 0., 62., 32.));
    let confirm = pill(tray, d, "确认操作", 10, rect(65., 1., 112., 30.), true);
    let _: () = msg_send![confirm,setEnabled:Bool::NO];
    hide(tray, true);
    card(chat, rect(16., 15., 504., 95.), paper(), 20., true);
    let entry = plain(
        chat,
        "消息",
        "输入消息或桌面指令…",
        rect(36., 74., 462., 25.),
        false,
    );
    typeface(entry, 15., 0.);
    let _: () = msg_send![entry,setTarget:d];
    let _: () = msg_send![entry,setAction:sel!(act:)];
    let _: () = msg_send![entry,setTag:1isize];
    let _: () = msg_send![w,setInitialFirstResponder:entry];
    let video_button = icon(
        chat,
        d,
        "屏幕感知",
        5,
        rect(25., 23., 36., 36.),
        "rectangle.dashed.badge.record",
    );
    let task = flat(chat, d, "桌面任务", 13, rect(68., 23., 84., 36.));
    glyph(
        task,
        "cursorarrow.click.2",
        "用模型规划输入框中的任务",
        13.,
        muted(),
    );
    let _: () = msg_send![task,setImagePosition:2usize];
    let _: () = msg_send![task,setTitle:&*ns(" 桌面任务")];
    let _: () = msg_send![task,setAccessibilityLabel:&*ns("桌面任务")];
    let stop = icon(chat, d, "停止", 2, rect(381., 23., 36., 36.), "stop.circle");
    hide(stop, true);
    let listen_button = icon(chat, d, "语音", 4, rect(421., 23., 36., 36.), "mic.fill");
    card(chat, rect(469., 24., 34., 34.), ink(), 17., false);
    let send = flat(chat, d, "发送", 1, rect(469., 24., 34., 34.));
    glyph(send, "arrow.up", "发送", 17., paper());
    let bars = wave(mini, 19., 33., 0.60);
    let mini_status = label(mini, "", rect(71., 7., 217., 17.), 11., false);
    tint(mini_status, rgb(178, 178, 189));
    let _: () = msg_send![mini_status,setLineBreakMode:4usize];
    let mini_hint = icon(
        mini,
        d,
        "设置",
        3,
        rect(294., 15., 35., 36.),
        "slider.horizontal.3",
    );
    let mini_stop = icon(mini, d, "停止", 2, rect(294., 15., 35., 36.), "stop.fill");
    for v in [mini_hint, mini_stop] {
        let _: () = msg_send![v,setContentTintColor:rgb(203,203,210)];
    }
    card(
        mini,
        rect(337., 13., 40., 40.),
        rgb(255, 255, 255),
        20.,
        false,
    );
    let mini_mic = icon(mini, d, "语音", 4, rect(337., 13., 40., 40.), "mic.fill");
    let expand = icon(
        mini,
        d,
        "展开对话",
        16,
        rect(380., 15., 38., 36.),
        "chevron.up",
    );
    let _: () = msg_send![expand,setContentTintColor:rgb(224,224,230)];
    let island = Island {
        shell,
        transition: None,
        chat,
        mini,
        state: Surface::Chat,
        back: Surface::Chat,
        welcome,
        scroll,
        model,
        tray,
        mini_mic,
        mini_status,
        mini_stop,
        mini_hint,
        stop,
        bars,
        meter: 0.,
        last_icons: None,
        last_title: String::new(),
        activity: Instant::now(),
    };
    let overlay = panel(rect(0., 0., 20., 20.), 0, "");
    let _: () = msg_send![overlay,setIgnoresMouseEvents:Bool::YES];
    let _: () = msg_send![overlay,setOpaque:Bool::NO];
    let clear: Obj = msg_send![class!(NSColor), clearColor];
    let _: () = msg_send![overlay,setBackgroundColor:clear];
    let _: () = msg_send![overlay,setHasShadow:Bool::NO];
    let v: Obj = msg_send![overlay, contentView];
    let _: () = msg_send![v,setWantsLayer:Bool::YES];
    let layer: Obj = msg_send![v, layer];
    let color: Obj = msg_send![class!(NSColor), systemTealColor];
    let cg: Obj = msg_send![color, CGColor];
    let _: () = msg_send![layer,setBorderColor:cg];
    let _: () = msg_send![layer,setBorderWidth:3f64];
    let _: () = msg_send![layer,setCornerRadius:6f64];
    let speaker: Retained<AnyObject> = msg_send![class!(NSSpeechSynthesizer), new];
    let speaker = Retained::into_raw(speaker);
    let (tx, rx) = UiSender::channel();
    let lab = group(chat, rect(18., 328., 500., 73.));
    card(lab, rect(0., 0., 500., 73.), wash(), 14., false);
    label(lab, "练习文稿", rect(16., 40., 105., 22.), 14., true);
    let check: Obj =
        msg_send![class!(NSButton),checkboxWithTitle:&*ns("自动保存"),target:NIL,action:sel!(act:)];
    add(lab, check, rect(14., 10., 118., 24.));
    let preview = pill(lab, d, "预览", 15, rect(140., 10., 68., 29.), false);
    let result = label(lab, "尚未预览", rect(234., 14., 135., 21.), 13., true);
    flat(lab, d, "退出练习", 14, rect(398., 21., 88., 32.));
    hide(lab, true);
    let demo = practice::Practice {
        window: lab,
        check,
        button: preview,
        result,
        active: false,
    };
    let mut app = App {
        headless: false,
        demo,
        compact: false,
        island,
        resume_voice: None,
        playback: crate::dialogue::Playback::default(),
        restart_after_read: false,
        echo_tail: None,
        ducked: None,
        final_utterance: false,
        start: Instant::now(),
        refreshed: None,
        w,
        log,
        entry,
        status,

        settings,
        overlay,
        session: Session::default(),
        profile,
        tx,
        rx,
        pid: active(),
        video: None,
        vid: 0,
        voice: None,
        mic: 0,
        utterance: None,
        job: None,
        suspended: None,
        switching: None,
        yield_button,
        motion: None,
        http: None,
        streaming: false,
        confirm,
        listen_button,
        video_button,
        last_label: None,
        mic_on: false,
        last_input: Instant::now(),
        video_pending: false,
        marker: None,
        esc: None,
        speaker,
        query: None,
    };
    app.refresh_surface();
    let used: bool = {
        let f: Bool = msg_send![defaults(),boolForKey:&*ns("useIsland")];
        f.as_bool()
    };
    if used && std::env::args().len() == 1 {
        app.switch_surface(Surface::Mini)
    }
    app
}
pub unsafe fn menus(app: Obj) {
    let menu: Retained<AnyObject> = msg_send![class!(NSMenu), new];
    for (name, items) in [
        (
            "WaLi-Skydive",
            vec![("退出 WaLi-Skydive", sel!(terminate:), "q")],
        ),
        (
            "编辑",
            vec![
                ("撤销", sel!(undo:), "z"),
                ("剪切", sel!(cut:), "x"),
                ("复制", sel!(copy:), "c"),
                ("粘贴", sel!(paste:), "v"),
                ("全选", sel!(selectAll:), "a"),
            ],
        ),
    ] {
        let item: Retained<AnyObject> = msg_send![class!(NSMenuItem), new];
        let sub: Retained<AnyObject> = msg_send![class!(NSMenu), new];
        let _: () = msg_send![&*sub,setTitle:&*ns(name)];
        let _: () = msg_send![&*menu,addItem:&*item];
        let _: () = msg_send![&*item,setSubmenu:&*sub];
        for (title, action, key) in items {
            let _: Obj =
                msg_send![&*sub,addItemWithTitle:&*ns(title),action:action,keyEquivalent:&*ns(key)];
        }
    }
    let _: () = msg_send![app,setMainMenu:&*menu];
}

// Move the panel the shortest distance that exposes the target on the primary display.
pub fn avoid(panel: NSRect, target: NSRect, screen: NSRect) -> Option<NSPoint> {
    let x = target.origin.x;
    let y = target.origin.y;
    let right = x + target.size.width;
    let top = y + target.size.height;
    let w = panel.size.width;
    let h = panel.size.height;
    let p = panel.origin;
    if p.x >= right || p.x + w <= x || p.y >= top || p.y + h <= y {
        return None;
    }
    let min_x = screen.origin.x + 10.;
    let min_y = screen.origin.y + 65.;
    let max_x = screen.origin.x + screen.size.width - w - 10.;
    let max_y = screen.origin.y + screen.size.height - h - 48.;
    [
        NSPoint::new(x - w - 12., p.y),
        NSPoint::new(right + 12., p.y),
        NSPoint::new(p.x, top + 12.),
        NSPoint::new(p.x, y - h - 12.),
    ]
    .into_iter()
    .filter(|q| q.x >= min_x && q.y >= min_y && q.x <= max_x && q.y <= max_y)
    .min_by(|a, b| {
        (a.x - p.x)
            .hypot(a.y - p.y)
            .total_cmp(&(b.x - p.x).hypot(b.y - p.y))
    })
}
#[test]
fn move_only_when_blocking() {
    unsafe {
        let s = rect(0., 0., 1440., 900.);
        let p = rect(420., 360., 540., 480.);
        assert!(avoid(p, rect(70., 150., 100., 30.), s).is_none());
        let t = rect(480., 610., 60., 32.);
        let new = avoid(p, t, s).unwrap();
        assert!(new.x > 540.);
        assert!(avoid(NSRect::new(new, p.size), t, s).is_none());
    }
}
