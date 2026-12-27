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
unsafe extern "C-unwind" fn toggle_activity_action(_: &AnyObject, _: Sel, sender: Obj) {
    let tag: isize = msg_send![sender, tag];
    super::dispatch(|app| app.toggle_activity(tag));
}
unsafe extern "C-unwind" fn copy_answer_action(_: &AnyObject, _: Sel, sender: Obj) {
    let tag: isize = msg_send![sender, tag];
    super::dispatch(|app| app.copy_answer(tag));
}
pub unsafe fn build() -> App {
    let mut b = ClassBuilder::new(c"WaliActions", class!(NSObject)).unwrap();
    b.add_method(sel!(act:), action as unsafe extern "C-unwind" fn(_, _, _));
    b.add_method(
        sel!(toggleActivity:),
        toggle_activity_action as unsafe extern "C-unwind" fn(_, _, _),
    );
    b.add_method(
        sel!(copyAnswer:),
        copy_answer_action as unsafe extern "C-unwind" fn(_, _, _),
    );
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
    let title = label(chat, "WaLi", rect(24., 416., 210., 28.), 16., true);
    tint(title, ink());
    icon(
        chat,
        d,
        "电脑权限",
        30,
        rect(330., 413., 36., 36.),
        "lock.shield",
    );
    icon(
        chat,
        d,
        "新对话",
        9,
        rect(368., 413., 36., 36.),
        "square.and.pencil",
    );
    icon(
        chat,
        d,
        "设置",
        3,
        rect(406., 413., 36., 36.),
        "slider.horizontal.3",
    );
    icon(
        chat,
        d,
        "收起",
        16,
        rect(444., 413., 36., 36.),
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
    let transcript = transcript::Transcript::build(chat, d);
    let scroll = transcript.scroll;
    hide(scroll, true);
    // Plain text store kept for local assertions and as the backing transcript.
    let log: Allocated<AnyObject> = msg_send![class!(NSTextView), alloc];
    let log: Retained<AnyObject> = msg_send![log,initWithFrame:rect(0.,0.,488.,248.)];
    let log = Retained::as_ptr(&log) as Obj;
    let _: () = msg_send![log,setEditable:Bool::NO];
    let _: () = msg_send![log,setDrawsBackground:Bool::NO];
    let _: () = msg_send![log,setTextContainerInset:NSSize::new(6.,10.)];
    let _: () = msg_send![log,setVerticallyResizable:Bool::YES];
    let _: () = msg_send![log,setMaxSize:NSSize::new(500.,1e7)];
    let status = label(chat, "", rect(24., 120., 487., 20.), 12., false);
    let _: () = msg_send![status,setLineBreakMode:4usize];
    let confirm = pill(chat, d, "确认操作", 10, rect(396., 116., 112., 30.), true);
    let _: () = msg_send![confirm,setEnabled:Bool::NO];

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
    let picker = |tag: isize, title: &str, frame: NSRect| {
        let pop: Retained<AnyObject> = msg_send![class!(NSPopUpButton), new];
        let v = add(chat, Retained::as_ptr(&pop) as Obj, frame);
        let _: () = msg_send![v,setBordered:Bool::NO];
        let _: () = msg_send![v,setTarget:d];
        let _: () = msg_send![v,setAction:sel!(act:)];
        let _: () = msg_send![v,setTag:tag];
        let _: () = msg_send![v,setAccessibilityLabel:&*ns(title)];
        let _: () = msg_send![v,setToolTip:&*ns(title)];
        let cell: Obj = msg_send![v, cell];
        let _: () = msg_send![cell,setLineBreakMode:4isize];
        typeface(v, 13., 0.22);
        v
    };
    let effort = picker(43, "推理强度", rect(32., 26., 116., 30.));
    let model = picker(42, "切换模型", rect(166., 26., 246., 30.));
    let listen_button = icon(chat, d, "语音", 4, rect(421., 23., 36., 36.), "mic.fill");
    card(chat, rect(469., 24., 34., 34.), ink(), 17., false);
    let send = flat(chat, d, "发送", 1, rect(469., 24., 34., 34.));
    glyph(send, "arrow.up", "发送", 17., paper());
    let bars = wave_mini(mini, BAR_X, MINI / 2.);
    let mini_status = label(mini, "", rect(48., 4., 152., 12.), 9.5, false);
    typeface(mini_status, 9.5, 0.23);
    tint(mini_status, rgb(143, 157, 194));
    let _: () = msg_send![mini_status,setLineBreakMode:4usize];
    let mini_hint = icon(
        mini,
        d,
        "设置",
        3,
        rect(206., 7., 24., 26.),
        "slider.horizontal.3",
    );
    glyph(
        mini_hint,
        "slider.horizontal.3",
        "设置",
        12.,
        rgb(198, 210, 236),
    );
    let mini_stop = icon(mini, d, "停止", 2, rect(206., 7., 24., 26.), "stop.fill");
    glyph(mini_stop, "stop.fill", "停止", 11., rgb(255, 114, 132));
    let mini_mic_bg = card(
        mini,
        rect(260., 5., 30., 30.),
        rgb(244, 247, 255),
        15.,
        false,
    );
    let mini_mic = icon(mini, d, "语音", 4, rect(260., 5., 30., 30.), "mic.fill");
    glyph(mini_mic, "mic.fill", "语音", 11.5, rgb(13, 18, 36));
    let expand = icon(
        mini,
        d,
        "展开对话",
        16,
        rect(232., 7., 24., 26.),
        "chevron.up",
    );
    glyph(expand, "chevron.up", "展开对话", 11., rgb(205, 216, 240));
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
        last_stopping: None,
        effort,
        mini_mic,
        mini_mic_bg,
        mini_status,
        mini_stop,
        mini_hint,
        send,
        bars,
        meter: 0.,
        rest: (0., 0.),
        moved_at: None,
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
    let cg: *mut island::CGColor = msg_send![color, CGColor];
    let _: () = msg_send![layer,setBorderColor:cg];
    let _: () = msg_send![layer,setBorderWidth:3f64];
    let _: () = msg_send![layer,setCornerRadius:6f64];
    let speaker: Retained<AnyObject> = msg_send![class!(NSSpeechSynthesizer), new];
    let speaker = Retained::into_raw(speaker);
    let reader = unsafe { voice::Reader::new(speaker) };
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
    let session = Session::default();
    let conversation = conversation::Channel::with_session_id(session.session_id());
    let mut app = App {
        input_router: input_router::Router::default(),
        headless: false,
        archive: archive::Archive::build(chat, d),
        demo,
        compact: false,
        island,
        resume_voice: None,
        playback: crate::dialogue::Playback::default(),
        duplex: crate::realtime::Duplex::default(),
        restart_after_read: false,
        echo_tail: None,
        final_utterance: false,
        start: Instant::now(),
        refreshed: None,
        w,
        log,
        transcript: RefCell::new(transcript),
        entry,
        status,

        settings,
        access: permissions::Access::build(chat, d),
        overlay,
        session,
        profile,
        tx,
        rx,
        pid: active(),
        video: None,
        vid: 0,
        capture: video::CaptureOwnership::default(),
        voice: None,
        mic: 0,
        utterance: None,
        job: None,
        run_channel: None,
        last_reply: None,
        last_turn_was_conversation: false,
        suspended: None,
        resume_carry: None,
        taken_over: false,
        switching: None,
        motion: None,
        http: None,
        streaming: false,
        confirm,
        listen_button,
        last_label: None,
        last_action: None,
        last_calculation: None,
        last_search: None,
        last_utterance: None,
        unmatched_app: None,
        mic_on: false,
        last_input: Instant::now(),
        agent_capture: None,
        marker: None,
        esc: None,
        reader,
        doubao_player: voice::PcmPlayer::new(),
        doubao_ready: false,
        doubao_text: String::new(),
        doubao_turn: Default::default(),
        voice_routing: Default::default(),
        doubao_tool: None,
        query: None,
        agent_steps: 0,
        run_prompt: 0,
        run_completion: 0,
        conversation,
        task_activity: String::new(),
        attention: crate::attention::Attention::default(),
        guidance: crate::guidance::Session::new(crate::guidance::Controls::default()),
        history_delete_pending: false,
        attention_clock: Instant::now(),
    };
    if let Err(e) = app.init_archive() {
        app.history_error(&e)
    }
    // Normal launches prepare the speech engines while the window settles, so
    // the first spoken reply does not also pay for loading the TTS model.
    if super::cli_args().len() == 1 && app.settings.speak_enabled {
        app.reader.prewarm();
    }
    app.refresh_surface();
    let used: bool = {
        let key = ns("useIsland");
        let stored: Obj = msg_send![defaults(), objectForKey:&*key];
        if stored.is_null() {
            true
        } else {
            let f: Bool = msg_send![defaults(),boolForKey:&*key];
            f.as_bool()
        }
    };
    if used && super::cli_args().len() == 1 {
        app.switch_surface(Surface::Mini)
    }
    let frame: NSRect = msg_send![app.w, frame];
    app.island.rest = (frame.origin.x, frame.origin.y);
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
