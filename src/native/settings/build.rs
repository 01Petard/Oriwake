// [INPUT]: 原生控件与设置快照。
// [OUTPUT]: 构造通用、模型、语音、权限与数据四页。
// [POS]: 由 native/settings.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl Settings {
    pub unsafe fn build(parent: Obj, d: Obj, p: &Profile) -> Self {
        let root = base(parent, Surface::Config);
        let side = SIDEBAR;
        card(root, rect(0., 0., side, CONFIG), wash(), 25., false);
        card(root, rect(side - 20., 0., 20., CONFIG), wash(), 0., false);
        card(root, rect(side - 0.5, 8., 0.5, CONFIG - 16.), line(), 0., false);
        icon(root, d, "返回", 18, rect(10., 500., 34., 38.), "chevron.left");
        label(root, "设置", rect(50., 506., 74., 26.), 18., true);
        let nav = [
            ("通用", "slider.horizontal.3", 77isize),
            ("模型", "cpu", 40),
            ("语音", "waveform", 78),
            ("权限与数据", "lock.shield", 41),
        ];
        let mut tab_bgs = [NIL; 4];
        let mut tabs = [NIL; 4];
        for (i, (title, symbol_name, tag)) in nav.into_iter().enumerate() {
            let y = 440. - i as f64 * 46.;
            let item = group(root, rect(10., y, 120., 40.));
            let bg = card(item, rect(0., 0., 120., 40.), paper(), 10., true);
            let b = flat(item, d, &format!(" {title}"), tag, rect(9., 0., 108., 40.));
            glyph(b, symbol_name, title, 14., ink());
            let _: () = msg_send![b,setImagePosition:2usize];
            let _: () = msg_send![b,setAlignment:0isize];
            let layer: Obj = msg_send![b, layer];
            let _: () = msg_send![layer,setCornerRadius:10f64];
            let _: () = msg_send![b,setAccessibilityLabel:&*ns(title)];
            tab_bgs[i] = bg;
            tabs[i] = b;
        }
        let version = label(
            root,
            concat!("Oriwake  ", env!("CARGO_PKG_VERSION")),
            rect(21., 17., 110., 20.),
            11.5,
            false,
        );
        tint(version, muted());
        let general = group(root, rect(side, 0., WIDTH, CONFIG));
        label(general, "通用", rect(22., 506., 220., 26.), 18., true);
        let panel = group(general, rect(22., 322., 492., 168.));
        card(panel, rect(0., 0., 492., 168.), paper(), 16., true);
        let pin = toggle(panel, d, "窗口置顶", "关闭后，其他应用可以遮住 Oriwake。", 110., "pin");
        let _: () = msg_send![pin, setTag:803isize];
        for (y, title, detail) in [(68., "唤出面板", "⌃ ⇧ 空格"), (18., "悬浮条复位", "双击悬浮条背景")]
        {
            card(panel, rect(16., y + 35., 460., 1.), line(), 0., false);
            label(panel, title, rect(18., y, 240., 22.), 13., true);
            label(panel, detail, rect(353., y, 130., 22.), 13., false);
        }
        label(general, "说到一半，随时改口。", rect(24., 264., 450., 28.), 17., true);
        for (i, (title, detail)) in [
            ("改当前", "“改到两分十秒”"),
            ("排下一项", "“做完再打开计算器”"),
            ("只停朗读", "“别念了”"),
        ]
        .iter()
        .enumerate()
        {
            let y = 217. - i as f64 * 42.;
            card(general, rect(22., y, 88., 28.), wash(), 14., false);
            let tag = label(general, title, rect(22., y + 4., 88., 20.), 12., true);
            center(tag);
            tint(tag, accent());
            label(general, detail, rect(123., y + 2., 350., 24.), 14., false);
        }
        pill(general, d, "关于 Oriwake", 805, rect(22., 19., 133., 34.), false);
        let model_page = group(root, rect(side, 0., WIDTH, CONFIG));
        let w = model_page;
        label(w, "模型设置", rect(24., 506., 220., 26.), 18., true);
        label(w, "服务商", rect(26., 464., 125., 21.), 13., true);
        card(w, rect(324., 458., 186., 34.), wash(), 9., false);
        let pop: Retained<AnyObject> = msg_send![class!(NSPopUpButton), new];
        let preset = add(w, Retained::as_ptr(&pop) as Obj, rect(332., 459., 170., 32.));
        let _: () = msg_send![preset,setBordered:Bool::NO];
        typeface(preset, 14., 0.);
        for (name, _, _) in PROVIDERS {
            let _: () = msg_send![preset,addItemWithTitle:&*ns(name)];
        }
        let _: () = msg_send![preset,addItemWithTitle:&*ns("自定义")];
        let _: () = msg_send![preset,setAccessibilityLabel:&*ns("内容模型预设")];
        let _: () = msg_send![preset,setTag:6isize];
        let _: () = msg_send![preset,setTarget:d];
        let _: () = msg_send![preset,setAction:sel!(act:)];

        for (title, y) in [("接口地址", 385.), ("API Key", 282.), ("模型 ID", 202.)] {
            label(w, title, rect(26., y + 42., 180., 20.), 13., true);
            card(w, rect(26., y, 484., 38.), paper(), 10., true);
        }
        let host = plain(
            w,
            "API Host",
            "https://example.com/v1",
            rect(37., 393., 462., 22.),
            false,
        );
        let preview = label(w, "", rect(27., 362., 482., 18.), 11.5, false);
        let _: () = msg_send![preview,setLineBreakMode:5usize];
        let key = plain(
            w,
            "API Key",
            "留空沿用此地址的钥匙串密钥",
            rect(37., 290., 392., 22.),
            false,
        );
        let eye = icon(w, d, "查看密钥", 44, rect(436., 285., 32., 32.), "eye");
        glyph(eye, "eye", "查看密钥", 14., muted());
        let copy = icon(w, d, "复制密钥", 45, rect(470., 285., 32., 32.), "doc.on.doc");
        glyph(copy, "doc.on.doc", "复制密钥", 14., muted());
        let model = plain(
            w,
            "Model",
            "输入模型 ID 或从列表选择",
            rect(37., 210., 370., 22.),
            false,
        );
        for f in [host, key, model] {
            let _: () = msg_send![f,setDelegate:d];
        }
        let _: () = msg_send![host,setNextKeyView:key];
        let _: () = msg_send![key,setNextKeyView:model];
        card(w, rect(418., 211., 1., 20.), line(), 0., false);
        let fetch = flat(w, d, "拉取模型", 21, rect(420., 205., 88., 32.));
        let test = pill(w, d, "测试连接", 8, rect(26., 149., 100., 33.), false);
        let tip = label(w, "", rect(138., 154., 372., 21.), 12., false);
        let _: () = msg_send![tip,setLineBreakMode:4usize];

        let voice_page = group(root, rect(side, 0., WIDTH, CONFIG));
        label(voice_page, "语音", rect(22., 506., 220., 26.), 18., true);
        let voice = group(voice_page, rect(22., 279., 492., 211.));
        label(voice_page, "打断与接续", rect(24., 223., 440., 24.), 15., true);
        for (i, line) in [
            "朗读中可以先叫一声「小奥」或「奥里」，再说新要求。",
            "「暂停」会保留进度。「停止」会取消当前任务并暂停队列。",
            "听写片段不会暂停任务。独立的新任务会排队。",
        ]
        .iter()
        .enumerate()
        {
            label(
                voice_page,
                line,
                rect(24., 188. - i as f64 * 26., 482., 22.),
                13.,
                false,
            );
        }
        card(voice_page, rect(22., 53., 492., 1.), line(), 0., false);
        label(
            voice_page,
            "模型与语音设置一起保存",
            rect(25., 17., 300., 20.),
            12.,
            false,
        );
        pill(voice_page, d, "保存并使用", 7, rect(386., 9., 128., 36.), true);
        card(voice, rect(0., 0., 492., 211.), paper(), 16., true);
        let purple: Obj = msg_send![class!(NSColor), systemPurpleColor];
        card(voice, rect(16., 164., 32., 32.), wash(), 9., false);
        symbol(voice, "waveform", rect(23., 171., 18., 18.), purple);
        label(voice, "语音对话", rect(58., 180., 230., 21.), 15., true);
        label(voice, "选择麦克风的输入方式", rect(58., 163., 240., 17.), 11.5, false);

        let popup: Retained<AnyObject> = msg_send![class!(NSPopUpButton), new];
        let voice_engine = add(voice, Retained::as_ptr(&popup) as Obj, rect(317., 165., 160., 32.));
        for name in ["系统听写", "豆包双工"] {
            let _: () = msg_send![voice_engine,addItemWithTitle:&*ns(name)];
        }
        let _: () = msg_send![voice_engine,setAccessibilityLabel:&*ns("语音对话方式")];
        let _: () = msg_send![voice_engine,setTarget:d];
        let _: () = msg_send![voice_engine,setAction:sel!(act:)];
        let _: () = msg_send![voice_engine,setTag:46isize];
        card(voice, rect(16., 155., 460., 1.), line(), 0., false);

        let local_panel = group(voice, rect(0., 0., 492., 154.));
        symbol(local_panel, "mic", rect(18., 123., 19., 19.), muted());
        label(
            local_panel,
            "在 Mac 上识别中文，需在「系统设置 → 键盘」中启用听写",
            rect(47., 121., 425., 22.),
            13.,
            false,
        );
        for y in [111., 61.] {
            card(local_panel, rect(16., y, 460., 1.), line(), 0., false);
        }
        let read = toggle(
            local_panel,
            d,
            "分句朗读",
            "使用系统声音逐句朗读回复",
            67.,
            "speaker.wave.2",
        );
        let duplex = toggle(
            local_panel,
            d,
            "允许语音打断",
            "识别到新指令时停止朗读，建议佩戴耳机",
            17.,
            "waveform",
        );
        let _: () = msg_send![read,setTag:19isize];
        let _: () = msg_send![duplex,setTag:20isize];

        let doubao_panel = group(voice, rect(0., 0., 492., 154.));
        label(doubao_panel, "API Key", rect(18., 121., 84., 22.), 13., true);
        let doubao_key = plain(
            doubao_panel,
            "豆包 API Key",
            "粘贴火山引擎 API Key",
            rect(108., 120., 215., 24.),
            false,
        );
        let _: () = msg_send![doubao_key,setDelegate:d];
        let doubao_eye = icon(doubao_panel, d, "查看豆包密钥", 49, rect(327., 118., 28., 28.), "eye");
        pill(
            doubao_panel,
            d,
            "获取 API Key ↗",
            47,
            rect(360., 117., 116., 30.),
            false,
        );
        card(doubao_panel, rect(16., 110., 460., 1.), line(), 0., false);

        label(doubao_panel, "音色", rect(18., 80., 84., 22.), 13., true);
        let popup: Retained<AnyObject> = msg_send![class!(NSPopUpButton), new];
        let doubao_voice = add(
            doubao_panel,
            Retained::as_ptr(&popup) as Obj,
            rect(105., 77., 141., 30.),
        );
        let _: () = msg_send![doubao_voice,setAccessibilityLabel:&*ns("豆包语音音色")];
        for (name, _) in crate::realtime::doubao::VOICES {
            let _: () = msg_send![doubao_voice,addItemWithTitle:&*ns(name)];
        }
        label(
            doubao_panel,
            "Seeduplex 1.2.6.1",
            rect(250., 81., 106., 19.),
            11.,
            false,
        );
        let doubao_test = pill(doubao_panel, d, "测试语音连接", 48, rect(360., 77., 116., 30.), false);
        card(doubao_panel, rect(16., 69., 460., 1.), line(), 0., false);
        label(
            doubao_panel,
            "在「API 调用」里开通「豆包端到端实时语音大模型」。",
            rect(18., 42., 334., 18.),
            11.5,
            false,
        );
        let activation = pill(
            doubao_panel,
            d,
            "前往开通 ↗",
            OPEN_DOUBAO_ACTIVATION,
            rect(360., 38., 116., 26.),
            false,
        );
        let _: () = msg_send![activation,setAccessibilityLabel:&*ns("在火山引擎开通豆包端到端实时语音大模型")];
        let _: () = msg_send![activation,setToolTip:&*ns(DOUBAO_ACTIVATION_URL)];
        let doubao_tip = label(doubao_panel, "", rect(18., 16., 456., 20.), 11.5, false);
        let _: () = msg_send![doubao_tip,setLineBreakMode:4usize];

        for (i, detail) in [
            "模型会收到当前指令、近期对话和必要的工具结果。",
            "看屏时还会发送画面或识别出的文字。输入「数据流」查看完整清单。",
        ]
        .iter()
        .enumerate()
        {
            label(w, detail, rect(26., 104. - i as f64 * 21., 484., 19.), 12., false);
        }
        let catalog = Catalog::build(w, d);
        card(w, rect(26., 64., 484., 1.), line(), 0., false);
        symbol(w, "lock.fill", rect(26., 25., 13., 15.), muted());
        label(w, "API Key 保存在本机钥匙串", rect(45., 22., 300., 20.), 12., false);
        pill_tone(w, d, "保存并使用", 7, rect(394., 14., 116., 36.), ink(), paper());
        let auth = group(root, rect(side, 0., WIDTH, CONFIG));
        label(auth, "权限与数据", rect(22., 506., 220., 26.), 18., true);
        pill(auth, d, "一键授权", 37, rect(404., 501., 110., 34.), true);
        let auth_hint = label(
            auth,
            "按需开启，授权后自动检查",
            rect(22., 469., 492., 22.),
            12.5,
            false,
        );
        let rows = [
            ("辅助功能", "定位控件、点击、输入和滚动", "cursorarrow.click.2"),
            (
                "录屏与系统录音",
                "在本机识别屏幕文字，不采集系统音频",
                "rectangle.dashed.badge.record",
            ),
            ("麦克风", "系统听写还需允许语音识别", "mic.fill"),
            ("文件与文件夹", "保存文档、读取桌面文件时开启", "folder"),
        ];
        let mut auth_buttons = Vec::new();
        for (i, (title, detail, symbol_name)) in rows.into_iter().enumerate() {
            let y = 402. - 70. * i as f64;
            card(auth, rect(22., y, 492., 60.), wash(), 14., false);
            let ic = icon(
                auth,
                d,
                title,
                31 + i as isize,
                rect(34., y + 12., 36., 36.),
                symbol_name,
            );
            let _: () = msg_send![ic,setContentTintColor:rgb(46,119,222)];
            label(auth, title, rect(82., y + 32., 290., 20.), 14., true);
            label(auth, detail, rect(82., y + 10., 300., 18.), 12., false);
            auth_buttons.push(pill(
                auth,
                d,
                "去开启",
                31 + i as isize,
                rect(388., y + 14., 110., 32.),
                false,
            ));
        }
        let auth_restart = group(auth, rect(22., 118., 492., 58.));
        card(auth_restart, rect(0., 0., 492., 58.), wash(), 14., false);
        symbol(
            auth_restart,
            "arrow.clockwise",
            rect(16., 19., 18., 20.),
            rgb(214, 124, 16),
        );
        label(
            auth_restart,
            "新权限需要重启应用后才能生效",
            rect(46., 18., 300., 22.),
            12.5,
            false,
        );
        pill_tone(
            auth_restart,
            d,
            "重启应用",
            38,
            rect(370., 11., 108., 36.),
            rgb(214, 124, 16),
            rgb(255, 255, 255),
        );
        hide(auth_restart, true);
        symbol(auth, "lock.fill", rect(23., 79., 12., 14.), muted());
        label(
            auth,
            "授权状态自动检测，权限仅在使用对应功能时生效",
            rect(42., 75., 470., 19.),
            12.,
            false,
        );
        label(
            auth,
            "历史保存在本机。输入「数据流清单」查看留存与外发项目。",
            rect(22., 34., 492., 22.),
            12.5,
            false,
        );
        hide(auth, true);
        let mut form = Self {
            view: root,
            pages: [general, model_page, voice_page, auth],
            pin,
            tab_bgs,
            tabs,
            tab: 0,
            auth_buttons,
            auth_hint,
            auth_restart,
            voice,
            catalog,
            fetch,
            preset,
            host,
            key,
            eye,
            key_shown: false,
            model,
            preview,
            tip,
            test,
            read,
            duplex,
            local_panel,
            doubao_panel,
            voice_engine,
            doubao_key,
            doubao_eye,
            doubao_voice,
            doubao_tip,
            doubao_test,
            doubao_key_shown: false,
            doubao_testing: false,
            doubao_enabled_state: saved_text("voiceEngine").as_deref() == Some("doubao"),
            doubao_voice_id: saved_text("doubaoVoice")
                .filter(|v| crate::realtime::doubao::VOICES.iter().any(|(_, id)| *id == v))
                .unwrap_or_else(|| crate::realtime::doubao::DEFAULT_VOICE.to_owned()),
            revision: 0,
            last_host: String::new(),
            last_model: String::new(),
            last_filter: String::new(),
            pending: None,
            speak_enabled: {
                let v: isize = msg_send![defaults(),integerForKey:&*ns("speak")];
                v == 1
            },
            duplex_enabled: {
                // A new key replaces the legacy `duplex` value so the earlier
                // off state cannot keep voice barge-in disabled after upgrade.
                let stored: Obj = msg_send![defaults(),objectForKey:&*ns("bargeIn")];
                stored.is_null() || {
                    let v: isize = msg_send![defaults(),integerForKey:&*ns("bargeIn")];
                    v == 1
                }
            },
        };
        form.reset(p);
        form
    }
}
