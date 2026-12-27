use super::*;
use super::{catalog::Catalog, island::*};
use crate::connection::{CUSTOM, PROVIDERS, endpoint};

const SIDEBAR: f64 = 140.;
pub(super) const OPEN_DOUBAO_ACTIVATION: isize = 76;
const DOUBAO_ACTIVATION_URL: &str =
    "https://console.volcengine.com/speech/new/experience/asr?projectName=default";

// A field filled only with asterisks mirrors the on-screen key mask and
// never counts as a typed secret.
fn is_mask(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c == '*')
}

pub(super) struct Settings {
    pub view: Obj,
    model_page: Obj,
    auth_page: Obj,
    tab_bgs: [Obj; 2],
    tabs: [Obj; 2],
    tab: usize,
    auth_buttons: Vec<Obj>,
    auth_hint: Obj,
    auth_restart: Obj,
    voice: Obj,
    fetch: Obj,
    catalog: Catalog,
    preset: Obj,
    pub host: Obj,
    key: Obj,
    eye: Obj,
    key_shown: bool,
    model: Obj,
    preview: Obj,
    tip: Obj,
    test: Obj,
    pub read: Obj,
    pub duplex: Obj,
    asr: Obj,
    local_panel: Obj,
    doubao_panel: Obj,
    voice_engine: Obj,
    doubao_key: Obj,
    doubao_eye: Obj,
    doubao_voice: Obj,
    doubao_tip: Obj,
    doubao_test: Obj,
    doubao_key_shown: bool,
    doubao_testing: bool,
    pub doubao_enabled_state: bool,
    pub doubao_voice_id: String,
    revision: u64,
    last_host: String,
    last_model: String,
    last_filter: String,
    pending: Option<tokio::task::AbortHandle>,
    pub speak_enabled: bool,
    pub duplex_enabled: bool,
}
unsafe fn saved_text(key: &str) -> Option<String> {
    let v: *const NSString = msg_send![defaults(),stringForKey:&*ns(key)];
    (!v.is_null()).then(|| (*v).to_string())
}
pub(super) unsafe fn load() -> Profile {
    let index: isize = msg_send![defaults(),integerForKey:&*ns("provider")];
    restore_effort(Profile::restore(
        index,
        saved_text("apiHost"),
        saved_text("model"),
    ))
}
unsafe fn symbol(w: Obj, name: &str, frame: NSRect, tint: Obj) {
    let image: Obj = msg_send![class!(NSImage),imageWithSystemSymbolName:&*ns(name),accessibilityDescription:NIL];
    if image.is_null() {
        return;
    }
    let v: Obj = msg_send![class!(NSImageView),imageViewWithImage:image];
    let _: () = msg_send![v,setImageScaling:3usize];
    let _: () = msg_send![v,setContentTintColor:tint];
    add(w, v, frame);
}
unsafe fn toggle(w: Obj, d: Obj, title: &str, help: &str, y: f64, icon: &str) -> Obj {
    symbol(w, icon, rect(18., y + 12., 19., 19.), muted());
    label(w, title, rect(47., y + 20., 340., 20.), 13., true);
    label(w, help, rect(47., y + 2., 365., 17.), 11.5, false);
    let v: Retained<AnyObject> = msg_send![class!(NSSwitch), new];
    let v = add(w, Retained::as_ptr(&v) as Obj, rect(429., y + 9., 44., 26.));
    let _: () = msg_send![v,setAccessibilityLabel:&*ns(title)];
    let _: () = msg_send![v,setTarget:d];
    let _: () = msg_send![v,setAction:sel!(act:)];
    v
}
unsafe extern "C-unwind" fn changed(_: &AnyObject, _: Sel, note: Obj) {
    let sender: Obj = msg_send![note, object];
    dispatch(|a| a.settings.edited(sender));
}
unsafe extern "C-unwind" fn reopen(_: &AnyObject, _: Sel, _: Obj, _: Bool) -> Bool {
    dispatch(|a| {
        let _: () = msg_send![a.w,makeKeyAndOrderFront:NIL];
    });
    Bool::YES
}
pub(super) unsafe fn register(b: &mut ClassBuilder) {
    b.add_method(
        sel!(applicationShouldHandleReopen:hasVisibleWindows:),
        reopen as unsafe extern "C-unwind" fn(_, _, _, _) -> _,
    );
    b.add_method(
        sel!(controlTextDidChange:),
        changed as unsafe extern "C-unwind" fn(_, _, _),
    );
}
impl Settings {
    pub unsafe fn build(parent: Obj, d: Obj, p: &Profile) -> Self {
        let root = base(parent, Surface::Config);
        let side = SIDEBAR;
        card(root, rect(0., 0., side, CONFIG), wash(), 25., false);
        card(root, rect(side - 20., 0., 20., CONFIG), wash(), 0., false);
        card(
            root,
            rect(side - 0.5, 8., 0.5, CONFIG - 16.),
            line(),
            0.,
            false,
        );
        icon(
            root,
            d,
            "返回",
            18,
            rect(10., 500., 34., 38.),
            "chevron.left",
        );
        label(root, "设置", rect(50., 506., 74., 26.), 18., true);
        let nav = [
            ("模型设置", "cpu", 40isize),
            ("授权设置", "lock.shield", 41isize),
        ];
        let mut tab_bgs = [NIL; 2];
        let mut tabs = [NIL; 2];
        for (i, (title, symbol_name, tag)) in nav.into_iter().enumerate() {
            let y = 440. - i as f64 * 46.;
            let item = group(root, rect(10., y, 120., 40.));
            let bg = card(item, rect(0., 0., 120., 40.), paper(), 10., true);
            let b = flat(item, d, &format!(" {title}"), tag, rect(0., 0., 120., 40.));
            glyph(b, symbol_name, title, 14., ink());
            let _: () = msg_send![b,setImagePosition:2usize];
            let _: () = msg_send![b,setAlignment:0isize];
            let layer: Obj = msg_send![b, layer];
            let _: () = msg_send![layer,setCornerRadius:10f64];
            let _: () = msg_send![b,setAccessibilityLabel:&*ns(title)];
            tab_bgs[i] = bg;
            tabs[i] = b;
        }
        let model_page = group(root, rect(side, 0., WIDTH, CONFIG));
        let w = model_page;
        label(w, "模型设置", rect(22., 506., 220., 26.), 18., true);
        let content = group(w, rect(22., 292., 492., 198.));
        card(content, rect(0., 0., 492., 198.), paper(), 16., true);
        let blue: Obj = msg_send![class!(NSColor), systemBlueColor];
        card(content, rect(16., 151., 32., 32.), wash(), 9., false);
        symbol(content, "cpu", rect(23., 158., 18., 18.), blue);
        label(content, "内容模型", rect(58., 167., 230., 21.), 15., true);
        label(
            content,
            "处理文字问答与桌面任务",
            rect(58., 150., 240., 17.),
            11.5,
            false,
        );

        let pop: Retained<AnyObject> = msg_send![class!(NSPopUpButton), new];
        let preset = add(
            content,
            Retained::as_ptr(&pop) as Obj,
            rect(317., 152., 160., 32.),
        );
        for (name, _, _) in PROVIDERS {
            let _: () = msg_send![preset,addItemWithTitle:&*ns(name)];
        }
        let _: () = msg_send![preset,addItemWithTitle:&*ns("自定义")];
        let _: () = msg_send![preset,setAccessibilityLabel:&*ns("内容模型预设")];
        let _: () = msg_send![preset,setTag:6isize];
        let _: () = msg_send![preset,setTarget:d];
        let _: () = msg_send![preset,setAction:sel!(act:)];

        for y in [142., 94., 61.] {
            card(content, rect(16., y, 460., 1.), line(), 0., false);
        }
        for (title, y) in [("API Host", 115.), ("API Key", 67.), ("Model", 35.)] {
            label(content, title, rect(18., y, 84., 21.), 13., true);
        }
        let host = plain(
            content,
            "API Host",
            "https://example.com/v1",
            rect(108., 115., 367., 22.),
            false,
        );
        let preview = label(content, "", rect(108., 96., 367., 18.), 11., false);
        let _: () = msg_send![preview,setLineBreakMode:5usize];
        let key = plain(
            content,
            "API Key",
            "留空沿用此地址的钥匙串密钥",
            rect(108., 66., 300., 22.),
            false,
        );
        let eye = icon(content, d, "查看密钥", 44, rect(414., 64., 30., 26.), "eye");
        icon(
            content,
            d,
            "复制密钥",
            45,
            rect(444., 64., 30., 26.),
            "doc.on.doc",
        );
        let model = plain(
            content,
            "Model",
            "输入模型 ID 或从列表选择",
            rect(108., 34., 247., 22.),
            false,
        );
        for f in [host, key, model] {
            let _: () = msg_send![f,setDelegate:d];
        }
        let _: () = msg_send![host,setNextKeyView:key];
        let _: () = msg_send![key,setNextKeyView:model];
        let fetch = pill(
            content,
            d,
            "拉取模型",
            21,
            rect(360., 31., 116., 27.),
            false,
        );
        let test = pill(
            content,
            d,
            "测试模型连接",
            8,
            rect(16., 5., 116., 25.),
            false,
        );
        let tip = label(content, "", rect(144., 7., 332., 21.), 11.5, false);
        let _: () = msg_send![tip,setLineBreakMode:4usize];

        let voice = group(w, rect(22., 65., 492., 211.));
        card(voice, rect(0., 0., 492., 211.), wash(), 16., true);
        let purple: Obj = msg_send![class!(NSColor), systemPurpleColor];
        card(voice, rect(16., 164., 32., 32.), paper(), 9., false);
        symbol(voice, "waveform", rect(23., 171., 18., 18.), purple);
        label(voice, "语音对话", rect(58., 180., 230., 21.), 15., true);
        label(
            voice,
            "选择开麦后的对话方式",
            rect(58., 163., 240., 17.),
            11.5,
            false,
        );

        let popup: Retained<AnyObject> = msg_send![class!(NSPopUpButton), new];
        let voice_engine = add(
            voice,
            Retained::as_ptr(&popup) as Obj,
            rect(317., 165., 160., 32.),
        );
        for name in ["本地听写", "豆包双工"] {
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
            "听写引擎",
            rect(47., 121., 120., 22.),
            13.,
            true,
        );
        let popup: Retained<AnyObject> = msg_send![class!(NSPopUpButton), new];
        let asr = add(
            local_panel,
            Retained::as_ptr(&popup) as Obj,
            rect(275., 117., 202., 30.),
        );
        let _: () = msg_send![asr,setAccessibilityLabel:&*ns("本地听写引擎")];
        for name in ["自动（优先 Apple）", "SenseVoice", "Vosk"] {
            let _: () = msg_send![asr,addItemWithTitle:&*ns(name)];
        }
        for y in [111., 61.] {
            card(local_panel, rect(16., y, 460., 1.), line(), 0., false);
        }
        let read = toggle(
            local_panel,
            d,
            "分句朗读",
            "回复每完成一句就开始朗读",
            67.,
            "speaker.wave.2",
        );
        let duplex = toggle(
            local_panel,
            d,
            "允许语音打断",
            "朗读时可直接开口打断，建议佩戴耳机",
            17.,
            "waveform",
        );
        let _: () = msg_send![read,setTag:19isize];
        let _: () = msg_send![duplex,setTag:20isize];

        let doubao_panel = group(voice, rect(0., 0., 492., 154.));
        label(
            doubao_panel,
            "API Key",
            rect(18., 121., 84., 22.),
            13.,
            true,
        );
        let doubao_key = plain(
            doubao_panel,
            "豆包 API Key",
            "粘贴火山引擎 API Key",
            rect(108., 120., 215., 24.),
            false,
        );
        let _: () = msg_send![doubao_key,setDelegate:d];
        let doubao_eye = icon(
            doubao_panel,
            d,
            "查看豆包密钥",
            49,
            rect(327., 118., 28., 28.),
            "eye",
        );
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
        let doubao_test = pill(
            doubao_panel,
            d,
            "测试语音连接",
            48,
            rect(360., 77., 116., 30.),
            false,
        );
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

        let catalog = Catalog::build(w, d);
        card(w, rect(22., 53., 492., 1.), line(), 0., false);
        pill(w, d, "保存并使用", 7, rect(386., 9., 128., 36.), true);
        let auth = group(root, rect(side, 0., WIDTH, CONFIG));
        label(auth, "授权设置", rect(22., 506., 220., 26.), 18., true);
        pill(auth, d, "一键授权", 37, rect(404., 501., 110., 34.), true);
        let auth_hint = label(
            auth,
            "按需开启，授权后自动检查",
            rect(22., 469., 492., 22.),
            12.5,
            false,
        );
        let rows = [
            (
                "辅助功能",
                "定位控件、点击、输入和滚动",
                "cursorarrow.click.2",
            ),
            (
                "录屏与系统录音",
                "在本机识别屏幕文字，不采集系统音频",
                "rectangle.dashed.badge.record",
            ),
            ("麦克风", "使用语音输入时开启", "mic.fill"),
            ("文件与文件夹", "保存文档、读取桌面文件时开启", "folder"),
        ];
        let mut auth_buttons = Vec::new();
        for (i, (title, detail, symbol_name)) in rows.into_iter().enumerate() {
            let y = 402. - 66. * i as f64;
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
        let auth_restart = group(auth, rect(22., 126., 492., 58.));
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
        hide(auth, true);
        let mut form = Self {
            view: root,
            model_page,
            auth_page: auth,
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
            asr,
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
                .filter(|v| {
                    crate::realtime::doubao::VOICES
                        .iter()
                        .any(|(_, id)| *id == v)
                })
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
    pub(super) fn showing_auth(&self) -> bool {
        self.tab == 1
    }
    pub(super) unsafe fn show_tab(&mut self, tab: usize) {
        let tab = tab.min(1);
        self.tab = tab;
        hide(self.model_page, tab != 0);
        hide(self.auth_page, tab != 1);
        for i in 0..2 {
            hide(self.tab_bgs[i], i != tab);
            let _: () =
                msg_send![self.tabs[i],setContentTintColor:if i == tab { ink() } else { muted() }];
            typeface(self.tabs[i], 14., if i == tab { 0.42 } else { 0.18 });
        }
    }
    pub(super) unsafe fn apply_access(&mut self, s: &super::permissions::Snapshot) {
        set(self.auth_hint, &s.hint);
        let warn = s.restart || s.pending_restart.iter().any(|p| *p);
        let _: () =
            msg_send![self.auth_hint,setTextColor:if warn { rgb(196, 122, 18) } else { muted() }];
        for (i, button) in self.auth_buttons.iter().take(3).enumerate() {
            let _: () = msg_send![*button,setTitle:&*ns(&s.titles[i])];
            let _: () =
                msg_send![*button,setContentTintColor:super::permissions::tone_color(s.tones[i])];
        }
        let (title, tone) = match s.desktop {
            1 => ("已授权 ✓", super::permissions::TONE_GREEN),
            2 => ("受限 ↗", super::permissions::TONE_AMBER),
            _ => ("去设置", super::permissions::TONE_INK),
        };
        if let Some(button) = self.auth_buttons.get(3) {
            let _: () = msg_send![*button,setTitle:&*ns(title)];
            let _: () = msg_send![*button,setContentTintColor:super::permissions::tone_color(tone)];
        }
        hide(self.auth_restart, !s.restart);
    }
    unsafe fn close_list(&mut self) {
        self.catalog.dismiss();
        self.last_filter.clear();
        hide(self.voice, false);
    }
    pub unsafe fn loaded(&mut self, id: u64, r: Result<Vec<String>, String>) {
        if self.revision != id {
            return;
        }
        self.pending = None;
        let _: () = msg_send![self.fetch,setEnabled:Bool::YES];
        let _: () = msg_send![self.fetch,setTitle:&*ns("拉取模型")];
        match r {
            Ok(items) => {
                self.feedback(&format!("共 {} 个模型 · 单击勾选", items.len()), muted());
                hide(self.voice, true);
                self.catalog.show(items, &text(self.model));
            }
            Err(e) => self.finish(id, Err(e)),
        }
    }
    unsafe fn feedback(&self, message: &str, color: Obj) {
        set(self.tip, message);
        let _: () = msg_send![self.tip,setToolTip:&*ns(message)];
        let _: () = msg_send![self.tip,setTextColor:color];
    }
    unsafe fn invalidate(&mut self) {
        self.revision += 1;
        let _: () = msg_send![self.fetch,setEnabled:Bool::YES];
        let _: () = msg_send![self.fetch,setTitle:&*ns("拉取模型")];
        if let Some(handle) = self.pending.take() {
            handle.abort()
        }
        let _: () = msg_send![self.test,setEnabled:Bool::YES];
        let _: () = msg_send![self.doubao_test,setEnabled:Bool::YES];
        if self.doubao_testing {
            self.doubao_testing = false;
            self.doubao_feedback(Self::DOUBAO_TIP, muted());
        }
        self.feedback("", muted());
    }
    unsafe fn update_preview(&mut self) {
        self.last_host = text(self.host);
        let (idx, message, color): (usize, String, Obj) = match endpoint(&text(self.host)) {
            Ok(url) => (
                Profile::preset_id(&url),
                format!("POST  {url}"),
                msg_send![class!(NSColor), secondaryLabelColor],
            ),
            Err(e) => (CUSTOM, e, msg_send![class!(NSColor), systemOrangeColor]),
        };
        let _: () = msg_send![self.preset,selectItemAtIndex:idx as isize];
        set(self.preview, &message);
        let _: () = msg_send![self.preview,setTextColor:color];
        let _: () = msg_send![self.preview,setToolTip:&*ns(&message)];
    }
    // AX setters and input methods can update a field without textDidChange.
    pub(super) unsafe fn sync_fields(&mut self) {
        if self.last_host != text(self.host) {
            self.edited(self.host)
        }
        if self.last_model != text(self.model) {
            self.edited(self.model)
        }
        if self.catalog.showing && self.last_filter != text(self.catalog.search) {
            self.edited(self.catalog.search)
        }
    }
    unsafe fn edited(&mut self, sender: Obj) {
        if sender == self.catalog.search {
            self.last_filter = text(self.catalog.search);
            self.catalog.filter(&text(self.model));
            return;
        }
        self.invalidate();
        if sender == self.host || sender == self.key {
            self.close_list()
        }
        if sender == self.model {
            self.last_model = text(self.model);
            self.catalog.paint(&self.last_model)
        }
        if sender == self.host {
            if !text(self.key).is_empty() {
                self.refresh_key();
                self.feedback(
                    "地址已修改，请重新填写密钥",
                    msg_send![class!(NSColor), secondaryLabelColor],
                );
            }
            self.update_preview()
        }
    }
    // Keychain lookup for the current host, mirroring Profile::account().
    unsafe fn stored_key(&self) -> Option<String> {
        let url = endpoint(&text(self.host)).ok()?;
        let i = Profile::preset_id(&url);
        let account = if i < 3 {
            PROVIDERS[i].0.to_owned()
        } else {
            format!("chat:{url}")
        };
        Profile::stored_key(&account)
    }
    // Mask the saved key with one asterisk per stored character (empty when
    // nothing is saved yet), so the field hints at its length like a password
    // field would.
    unsafe fn refresh_key(&mut self) {
        self.key_shown = false;
        glyph(self.eye, "eye", "查看密钥", 16., ink());
        let mask = self
            .stored_key()
            .map(|s| "*".repeat(s.chars().count()))
            .unwrap_or_default();
        set(self.key, &mask);
    }
    unsafe fn toggle_key(&mut self) {
        if self.key_shown {
            return self.refresh_key();
        }
        match self.stored_key() {
            Some(secret) => {
                self.key_shown = true;
                set(self.key, &secret);
                glyph(self.eye, "eye.slash", "隐藏密钥", 16., ink());
            }
            None => self.feedback(
                "钥匙串中没有已保存的密钥",
                msg_send![class!(NSColor), systemOrangeColor],
            ),
        }
    }
    unsafe fn copy_key(&mut self) {
        let typed = text(self.key).trim().to_owned();
        let secret = if typed.is_empty() || is_mask(&typed) {
            self.stored_key().unwrap_or_default()
        } else {
            typed
        };
        if secret.is_empty() {
            return self.feedback(
                "暂无可复制的密钥",
                msg_send![class!(NSColor), systemOrangeColor],
            );
        }
        let pb: Obj = msg_send![class!(NSPasteboard), generalPasteboard];
        let _: isize = msg_send![pb, clearContents];
        let ok: Bool = msg_send![
            pb,
            setString:&*ns(&secret),
            forType:&*ns("public.utf8-plain-text")
        ];
        self.feedback(
            if ok.as_bool() {
                "密钥已复制"
            } else {
                "复制失败"
            },
            msg_send![class!(NSColor), systemGreenColor],
        );
    }
    unsafe fn fill(&mut self, host: &str, model: &str) {
        self.invalidate();
        self.close_list();
        set(self.host, host);
        set(self.model, model);
        self.refresh_key();
        self.last_model = model.into();
        self.update_preview()
    }
    pub(super) fn doubao_enabled(&self) -> bool {
        self.doubao_enabled_state
    }
    pub(super) fn doubao_voice(&self) -> &str {
        &self.doubao_voice_id
    }
    pub(super) unsafe fn show_voice_mode(&mut self, doubao: bool) {
        hide(self.local_panel, doubao);
        hide(self.doubao_panel, !doubao);
        let _: () = msg_send![self.voice_engine,selectItemAtIndex:doubao as isize];
    }
    unsafe fn refresh_doubao_key(&mut self) {
        self.doubao_key_shown = false;
        glyph(self.doubao_eye, "eye", "查看豆包密钥", 15., ink());
        let mask = crate::realtime::doubao::stored_key()
            .map(|s| "*".repeat(s.chars().count()))
            .unwrap_or_default();
        set(self.doubao_key, &mask);
    }
    unsafe fn toggle_doubao_key(&mut self) {
        if self.doubao_key_shown {
            return self.refresh_doubao_key();
        }
        match crate::realtime::doubao::stored_key() {
            Some(secret) => {
                self.doubao_key_shown = true;
                set(self.doubao_key, &secret);
                glyph(self.doubao_eye, "eye.slash", "隐藏豆包密钥", 15., ink());
            }
            None => self.doubao_feedback(
                "钥匙串中还没有豆包 API Key，可点击「获取 API Key ↗」申请",
                msg_send![class!(NSColor), systemOrangeColor],
            ),
        }
    }
    unsafe fn doubao_feedback(&mut self, message: &str, color: Obj) {
        set(self.doubao_tip, message);
        let _: () = msg_send![self.doubao_tip,setToolTip:&*ns(message)];
        let _: () = msg_send![self.doubao_tip,setTextColor:color];
    }
    const DOUBAO_TIP: &'static str = "开通后获取 API Key 并粘贴到上方，密钥保存在本机钥匙串。";
    pub unsafe fn reset(&mut self, p: &Profile) {
        self.fill(&p.host, &p.model);
        let _: () = msg_send![self.read,setState:self.speak_enabled as isize];
        let d = defaults();
        let stored: Obj = msg_send![d, objectForKey:&*ns("asrMode")];
        // Unset preference defaults to SenseVoice (index 1); Apple's own
        // dictation ranks behind it for this app's vocabulary.
        let mode = if stored.is_null() {
            1
        } else {
            let m: isize = msg_send![d, integerForKey:&*ns("asrMode")];
            m.clamp(0, 2)
        };
        let _: () = msg_send![self.asr,selectItemAtIndex:mode];
        let _: () = msg_send![self.duplex,setState:self.duplex_enabled as isize];
        let on = saved_text("voiceEngine").as_deref() == Some("doubao");
        self.doubao_enabled_state = on;
        let saved_voice = saved_text("doubaoVoice").unwrap_or_default();
        let index = crate::realtime::doubao::VOICES
            .iter()
            .position(|(_, id)| *id == saved_voice)
            .unwrap_or(0);
        self.doubao_voice_id = crate::realtime::doubao::VOICES[index].1.to_owned();
        let _: () = msg_send![self.doubao_voice,selectItemAtIndex:index as isize];
        self.show_voice_mode(on);
        self.refresh_doubao_key();
        self.doubao_feedback(
            Self::DOUBAO_TIP,
            msg_send![class!(NSColor), secondaryLabelColor],
        );
        self.show_tab(0);
    }
    pub unsafe fn select(&mut self, p: &Profile) {
        let i: isize = msg_send![self.preset, indexOfSelectedItem];
        if i as usize == Profile::preset_id(&p.url) {
            self.fill(&p.host, &p.model)
        } else if let Some((_, model, host)) = PROVIDERS.get(i as usize) {
            self.fill(host, model)
        } else {
            self.fill("", "")
        }
        let window: Obj = msg_send![self.view, window];
        let _: Bool = msg_send![window,makeFirstResponder:self.host];
    }
    pub unsafe fn finish(&mut self, id: u64, r: Result<String, String>) {
        if id != self.revision {
            return;
        }
        self.pending = None;
        if self.doubao_testing {
            self.doubao_testing = false;
            let _: () = msg_send![self.doubao_test,setEnabled:Bool::YES];
            match &r {
                Ok(msg) => self.doubao_feedback(msg, msg_send![class!(NSColor), systemGreenColor]),
                Err(e) => self.doubao_feedback(e, msg_send![class!(NSColor), systemRedColor]),
            }
            return;
        }
        let _: () = msg_send![self.test,setEnabled:Bool::YES];
        match r {
            Ok(msg) => self.feedback(&msg, msg_send![class!(NSColor), systemGreenColor]),
            Err(e) => self.feedback(&e, msg_send![class!(NSColor), systemRedColor]),
        }
    }
}
impl App {
    pub(super) unsafe fn configure(&mut self, tag: isize) {
        let form = &mut self.settings;
        form.sync_fields();
        match tag {
            6 => return form.select(&self.profile),
            40 | 41 => {
                let tab = if tag == 41 { 1 } else { 0 };
                form.show_tab(tab);
                if tab == 1 {
                    self.access.recheck();
                    if let Some(s) = self.access.probe() {
                        form.apply_access(&s);
                    }
                }
                return;
            }
            18 => {
                form.reset(&self.profile);
                self.switch_surface(self.island.back);
                return;
            }
            22 | 23 => return form.catalog.page(tag == 23, &text(form.model)),
            24 => {
                form.close_list();
                form.invalidate();
                return;
            }
            100..=103 => {
                form.invalidate();
                form.catalog.choose((tag - 100) as usize, form.model);
                form.last_model = text(form.model);
                form.feedback("已勾选 · 保存后生效", muted());
                return;
            }
            19 | 20 => {
                let read: isize = msg_send![form.read, state];
                let duplex: isize = msg_send![form.duplex, state];
                if tag == 19 {
                    // Turning reading on also turns on direct voice barge-in;
                    // turning reading off disables its listening counterpart.
                    let _: () = msg_send![form.duplex,setState:(read == 1) as isize];
                }
                if tag == 20 && duplex == 1 {
                    let _: () = msg_send![form.read,setState:1isize];
                }
                return;
            }
            46 => {
                let on: isize = msg_send![form.voice_engine, indexOfSelectedItem];
                form.show_voice_mode(on == 1);
                return;
            }
            47 | OPEN_DOUBAO_ACTIVATION => {
                let activation = tag == OPEN_DOUBAO_ACTIVATION;
                let (address, opened, failed) = if activation {
                    (
                        DOUBAO_ACTIVATION_URL,
                        "已打开火山引擎控制台，开通服务后请点击「获取 API Key ↗」。",
                        "无法打开火山引擎控制台，可从「前往开通」的悬停提示查看网址。",
                    )
                } else {
                    (
                        crate::realtime::doubao::CONSOLE_URL,
                        "已打开火山引擎 API Key 管理页，创建密钥后请粘贴到上方。",
                        "无法打开 API Key 管理页，请在火山引擎语音控制台手动进入。",
                    )
                };
                let url: Obj = msg_send![class!(NSURL), URLWithString:&*ns(address)];
                let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
                let ok: Bool = if url.is_null() {
                    Bool::NO
                } else {
                    msg_send![ws, openURL:url]
                };
                if ok.as_bool() {
                    form.doubao_feedback(opened, muted());
                } else {
                    form.doubao_feedback(failed, msg_send![class!(NSColor), systemOrangeColor]);
                }
                return;
            }
            48 => {
                let typed = text(form.doubao_key).trim().to_owned();
                let key = if typed.is_empty() || is_mask(&typed) {
                    crate::realtime::doubao::stored_key().unwrap_or_default()
                } else {
                    typed
                };
                if key.is_empty() || key.chars().any(char::is_control) {
                    return form.doubao_feedback(
                        "请先粘贴火山引擎 API Key，或点击「获取 API Key ↗」申请",
                        msg_send![class!(NSColor), systemOrangeColor],
                    );
                }
                let idx: isize = msg_send![form.doubao_voice, indexOfSelectedItem];
                let voice = crate::realtime::doubao::VOICES
                    .get(idx as usize)
                    .map(|v| v.1)
                    .unwrap_or(crate::realtime::doubao::DEFAULT_VOICE)
                    .to_owned();
                form.invalidate();
                let id = form.revision;
                let tx = self.tx.clone();
                let _: () = msg_send![form.doubao_test,setEnabled:Bool::NO];
                form.doubao_testing = true;
                form.doubao_feedback(
                    "正在连接豆包实时语音…",
                    msg_send![class!(NSColor), secondaryLabelColor],
                );
                form.pending = Some(crate::model::spawn(async move {
                    let r = tokio::task::spawn_blocking(move || {
                        crate::realtime::doubao::test_connection(&key, &voice)
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("测试线程失败：{e}")));
                    let _ = tx.send(Event::Test(id, r));
                }));
                return;
            }
            49 => return form.toggle_doubao_key(),
            44 => return form.toggle_key(),
            45 => return form.copy_key(),
            _ => {}
        }
        form.invalidate();
        let id = form.revision;
        let model = text(form.model);
        let p = match Profile::new(&text(form.host), if tag == 21 { "catalog" } else { &model }) {
            Ok(p) => p,
            Err(e) => return form.finish(id, Err(e)),
        };
        // All-asterisk text only mirrors the on-screen mask; treat it as empty.
        let key = match text(form.key).trim() {
            typed if is_mask(typed) => String::new(),
            typed => typed.to_owned(),
        };
        if key.chars().any(char::is_control) {
            return form.finish(id, Err("请检查 API Key 格式".into()));
        }
        if tag == 21 {
            form.close_list();
            let tx = self.tx.clone();
            let _: () = msg_send![form.fetch,setEnabled:Bool::NO];
            let _: () = msg_send![form.fetch,setTitle:&*ns("拉取中…")];
            form.feedback("正在获取模型列表…", muted());
            form.pending = Some(crate::model::spawn(async move {
                let result = p.models((!key.is_empty()).then_some(key)).await;
                let _ = tx.send(Event::Models(id, result));
            }));
            return;
        }
        if tag == 8 {
            let tx = self.tx.clone();
            let _: () = msg_send![form.test,setEnabled:Bool::NO];
            form.feedback("正在连接…", msg_send![class!(NSColor), secondaryLabelColor]);
            form.pending = Some(crate::model::spawn(async move {
                let start = Instant::now();
                let r = p
                    .test((!key.is_empty()).then_some(key))
                    .await
                    .map(|_| format!("连接成功 · {} ms", start.elapsed().as_millis()));
                let _ = tx.send(Event::Test(id, r));
            }));
            return;
        }
        if let Err(e) = p.save_key(&key) {
            return form.finish(id, Err(e));
        }
        let d = defaults();
        for (name, value) in [("apiHost", &p.host), ("model", &p.model)] {
            let _: () = msg_send![d,setObject:&*ns(value),forKey:&*ns(name)];
        }
        let mode: isize = msg_send![form.asr, indexOfSelectedItem];
        let _: () = msg_send![d,setInteger:mode,forKey:&*ns("asrMode")];
        for (name, switch) in [("speak", form.read), ("bargeIn", form.duplex)] {
            let state: isize = msg_send![switch, state];
            let _: () = msg_send![d,setInteger:state,forKey:&*ns(name)];
        }
        let speak: isize = msg_send![form.read, state];
        let duplex: isize = msg_send![form.duplex, state];
        form.speak_enabled = speak == 1;
        form.duplex_enabled = duplex == 1;
        // 语音对话引擎：本地听写 / 豆包端到端实时语音。
        let voice_engine: isize = msg_send![form.voice_engine, indexOfSelectedItem];
        let doubao_on = voice_engine == 1;
        let typed_key = text(form.doubao_key).trim().to_owned();
        let typed_key = if is_mask(&typed_key) {
            String::new()
        } else {
            typed_key
        };
        if !typed_key.is_empty()
            && let Err(e) = crate::realtime::doubao::save_key(&typed_key)
        {
            return form.doubao_feedback(&e, msg_send![class!(NSColor), systemRedColor]);
        }
        if doubao_on && crate::realtime::doubao::stored_key().is_none() {
            return form.doubao_feedback(
                "启用豆包双工前请先填写 API Key，或点击「获取 API Key ↗」申请",
                msg_send![class!(NSColor), systemOrangeColor],
            );
        }
        let voice_idx: isize = msg_send![form.doubao_voice, indexOfSelectedItem];
        let voice_id = crate::realtime::doubao::VOICES
            .get(voice_idx as usize)
            .map(|v| v.1)
            .unwrap_or(crate::realtime::doubao::DEFAULT_VOICE);
        let _: () = msg_send![d,setObject:&*ns(if doubao_on {"doubao"} else {"local"}),forKey:&*ns("voiceEngine")];
        let _: () = msg_send![d,setObject:&*ns(voice_id),forKey:&*ns("doubaoVoice")];
        form.doubao_enabled_state = doubao_on;
        form.doubao_voice_id = voice_id.to_owned();
        form.refresh_doubao_key();
        let changed = self.profile.url != p.url;
        if changed {
            self.cancel_request();
            self.session.reset();
            self.last_action = None;
            self.last_search = None;
            self.last_utterance = None;
            self.unmatched_app = None;
            self.last_label = None;
            self.clear_log();
        }
        self.profile = restore_effort(p);
        if changed && let Err(e) = self.restore_archive() {
            return self.history_error(&e);
        }
        self.island.last_title.clear();
        self.settings.refresh_key();
        self.settings.close_list();
        let _: () = msg_send![d,setBool:Bool::YES,forKey:&*ns("useIsland")];
        self.switch_surface(Surface::Mini);
        set(
            self.status,
            &format!(
                "已保存 · {} · {} · {}",
                self.profile.name(),
                self.profile.model,
                if doubao_on {
                    "语音：豆包双工"
                } else {
                    "语音：本地听写"
                }
            ),
        );
    }
}

impl Settings {
    pub(super) unsafe fn smoke(&mut self) {
        let gateway = Profile::preset(3);
        self.fill(&gateway.host, &gateway.model);
        assert_eq!(
            text(self.preview),
            "POST  http://127.0.0.1:8777/v1/chat/completions"
        );
        let index: isize = msg_send![self.preset, indexOfSelectedItem];
        assert_eq!(index, 3);
        set(self.key, "dummy");
        set(self.host, "https://gateway.example/v1");
        self.edited(self.host);
        // The key now shows the asterisk mask (or stays empty) for the host.
        assert!(text(self.key).is_empty() || is_mask(&text(self.key)));
        let old = self.revision;
        set(self.key, "temporary-demo-key");
        self.fill("https://gateway.example/v1", "test");
        assert!(text(self.key).is_empty() || is_mask(&text(self.key)));
        self.finish(old, Ok("stale".into()));
        assert!(text(self.tip).is_empty());
        assert_eq!(
            text(self.preview),
            "POST  https://gateway.example/v1/chat/completions"
        );
        let index: isize = msg_send![self.preset, indexOfSelectedItem];
        assert_eq!(index, CUSTOM as isize);
        self.example(true);
        self.catalog.page(true, &text(self.model));
        self.catalog.choose(0, self.model);
        self.last_model = text(self.model);
        assert_eq!(text(self.model), "glm-5");
        set(self.catalog.search, "FLASH");
        self.edited(self.catalog.search);
        self.catalog.choose(0, self.model);
        assert_eq!(text(self.model), "deepseek-flash");
        let prev = self.revision;
        self.edited(self.key);
        self.loaded(prev, Ok(vec!["outdated".into()]));
        assert!(!self.catalog.showing);
        self.show_tab(1);
        assert!(self.showing_auth());
        self.show_tab(0);
        assert!(!self.showing_auth());
        // Eye icon: nothing stored for the demo host, so it only reports back.
        self.toggle_key();
        assert!(!self.key_shown);
        assert_eq!(text(self.tip), "钥匙串中没有已保存的密钥");
        // Copy falls back to the field when typed text is present.
        set(self.key, "typed-secret");
        self.copy_key();
        assert_eq!(text(self.tip), "密钥已复制");
        // The asterisk mask never leaks into a saved key.
        set(self.key, "*****");
        assert_eq!(
            match text(self.key).trim() {
                typed if is_mask(typed) => String::new(),
                typed => typed.to_owned(),
            },
            String::new()
        );
        // 语音对话卡片：豆包双工与本地听写面板互斥切换。
        let prev_mode = self.doubao_enabled_state;
        self.show_voice_mode(true);
        let local_hidden: Bool = msg_send![self.local_panel, isHidden];
        let doubao_hidden: Bool = msg_send![self.doubao_panel, isHidden];
        assert!(local_hidden.as_bool() && !doubao_hidden.as_bool());
        let selected: isize = msg_send![self.voice_engine, indexOfSelectedItem];
        assert_eq!(selected, 1);
        self.feedback("模型测试反馈", muted());
        self.doubao_testing = true;
        self.finish(self.revision, Ok("语音测试反馈".into()));
        assert_eq!(text(self.tip), "模型测试反馈");
        assert_eq!(text(self.doubao_tip), "语音测试反馈");
        self.show_voice_mode(false);
        let local_hidden: Bool = msg_send![self.local_panel, isHidden];
        let doubao_hidden: Bool = msg_send![self.doubao_panel, isHidden];
        assert!(!local_hidden.as_bool() && doubao_hidden.as_bool());
        let selected: isize = msg_send![self.voice_engine, indexOfSelectedItem];
        assert_eq!(selected, 0);
        self.show_voice_mode(prev_mode);
        println!(
            "settings: paging, search, selection, scoped key, voice engine switch and stale response verified"
        );
    }
    pub unsafe fn example(&mut self, show: bool) {
        let p = Profile::preset(3);
        self.reset(&p);
        if show {
            self.loaded(
                self.revision,
                Ok([
                    "deepseek-chat",
                    "deepseek-flash",
                    "deepseek-reasoner",
                    "glm-4.5",
                    "glm-5",
                ]
                .iter()
                .map(|s| s.to_string())
                .collect()),
            );
        }
    }
}

fn effort_key(p: &Profile) -> String {
    format!("effort:{}:{}", p.url, p.model)
}
unsafe fn restore_effort(mut p: Profile) -> Profile {
    let saved = saved_text(&effort_key(&p));
    p.effort = p
        .efforts()
        .iter()
        .position(|e| Some(e.1) == saved.as_deref())
        .unwrap_or(0);
    p
}
impl Settings {
    pub(super) unsafe fn cache_models(&self, id: u64, result: &Result<Vec<String>, String>) {
        if id != self.revision {
            return;
        }
        if let Ok(models) = result
            && let Ok(url) = endpoint(&text(self.host))
            && let Ok(json) = serde_json::to_string(models)
        {
            let _: () =
                msg_send![defaults(),setObject:&*ns(&json),forKey:&*ns(&format!("models:{url}"))];
        }
    }
}
impl App {
    pub(super) unsafe fn refresh_options(&mut self, locked: bool) {
        let ui = &mut self.island;
        let p = &self.profile;
        let _: () = msg_send![ui.model,setEnabled:Bool::new(!locked)];
        let _: () = msg_send![ui.effort,setEnabled:Bool::new(!locked)];
        if ui.last_title == p.model {
            return;
        }
        ui.last_title = p.model.clone();
        let _: () = msg_send![ui.effort, removeAllItems];
        for (title, _) in p.efforts() {
            let _: () = msg_send![ui.effort,addItemWithTitle:&*ns(title)];
        }
        let _: () = msg_send![ui.effort,selectItemAtIndex:p.effort as isize];
        let _: () = msg_send![ui.model, removeAllItems];
        let _: () = msg_send![ui.model,addItemWithTitle:&*ns(&p.model)];
        let models = saved_text(&format!("models:{}", p.url))
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default();
        for name in models {
            if name != p.model && name != "模型设置…" && name != "拉取模型…" {
                let _: () = msg_send![ui.model,addItemWithTitle:&*ns(&name)];
            }
        }
        for name in ["拉取模型…", "模型设置…"] {
            let _: () = msg_send![ui.model,addItemWithTitle:&*ns(name)];
        }
        let _: () = msg_send![ui.model,selectItemAtIndex:0isize];
        let _: () = msg_send![ui.model,setToolTip:&*ns(&p.model)];
        let _: () = msg_send![ui.model, sizeToFit];
        let f: NSRect = msg_send![ui.model, frame];
        let w = f.size.width.clamp(92., 246.);
        let _: () = msg_send![ui.model,setFrame:rect(412.-w,26.,w,30.)];
        let _: () = msg_send![ui.effort,setFrame:rect(296.-w,26.,108.,30.)];
    }

    pub(super) unsafe fn choose_option(&mut self, tag: isize) {
        if tag == 43 {
            let index: isize = msg_send![self.island.effort, indexOfSelectedItem];
            if let Some((_, value)) = self.profile.efforts().get(index as usize) {
                self.profile.effort = index as usize;
                let _: () = msg_send![defaults(),setObject:&*ns(value),forKey:&*ns(&effort_key(&self.profile))];
            }
            return;
        }
        let menu = self.island.model;
        let index: isize = msg_send![menu, indexOfSelectedItem];
        let count: isize = msg_send![menu, numberOfItems];
        if index <= 0 {
            return;
        }
        if index >= count - 2 {
            let _: () = msg_send![menu,selectItemAtIndex:0isize];
            self.handle(3);
            if index == count - 2 {
                self.configure(21);
            }
            return;
        }
        let title: *const NSString = msg_send![menu, titleOfSelectedItem];
        if title.is_null() {
            return;
        }
        let Ok(p) = Profile::new(&self.profile.host, &(*title).to_string()) else {
            return;
        };
        let _: () = msg_send![defaults(),setObject:&*ns(&p.model),forKey:&*ns("model")];
        self.profile = restore_effort(p);
        self.refresh_surface();
    }
}
