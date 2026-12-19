use super::*;
use super::{catalog::Catalog, island::*};
use crate::connection::{CUSTOM, PROVIDERS, endpoint};

pub(super) struct Settings {
    pub view: Obj,
    voice: Obj,
    fetch: Obj,
    catalog: Catalog,
    preset: Obj,
    pub host: Obj,
    key: Obj,
    model: Obj,
    preview: Obj,
    tip: Obj,
    test: Obj,
    pub read: Obj,
    pub duplex: Obj,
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
    Profile::restore(index, saved_text("apiHost"), saved_text("model"))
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
    let blue = ink();
    symbol(w, icon, rect(17., y + 12., 21., 21.), blue);
    label(w, title, rect(53., y + 21., 370., 21.), 14., true);
    label(w, help, rect(53., y + 1., 400., 18.), 12., false);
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
        let w = base(parent, Surface::Config);
        icon(w, d, "返回", 18, rect(14., 500., 36., 40.), "chevron.left");
        label(w, "模型与语音", rect(58., 506., 200., 26.), 18., true);
        let pop: Retained<AnyObject> = msg_send![class!(NSPopUpButton), new];
        let preset = add(
            w,
            Retained::as_ptr(&pop) as Obj,
            rect(364., 503., 153., 32.),
        );
        for (name, _, _) in PROVIDERS {
            let _: () = msg_send![preset,addItemWithTitle:&*ns(name)];
        }
        let _: () = msg_send![preset,addItemWithTitle:&*ns("自定义")];
        let _: () = msg_send![preset,setAccessibilityLabel:&*ns("快速填入预设")];
        let _: () = msg_send![preset,setTag:6isize];
        let _: () = msg_send![preset,setTarget:d];
        let _: () = msg_send![preset,setAction:sel!(act:)];
        card(w, rect(22., 303., 492., 180.), paper(), 16., true);
        for (title, y) in [("API Host", 445.), ("API Key", 377.), ("Model", 320.)] {
            label(w, title, rect(40., y, 84., 22.), 13., true);
        }
        let host = plain(
            w,
            "API Host",
            "https://example.com/v1",
            rect(131., 445., 360., 22.),
            false,
        );
        let preview = label(w, "", rect(131., 422., 360., 19.), 11.5, false);
        let _: () = msg_send![preview,setLineBreakMode:5usize];
        for y in [412., 358.] {
            card(w, rect(40., y, 456., 0.5), line(), 0., false);
        }
        let key = plain(
            w,
            "API Key",
            "留空沿用此地址的钥匙串密钥",
            rect(131., 376., 360., 22.),
            true,
        );
        let model = plain(
            w,
            "Model",
            "输入模型 ID 或从列表选择",
            rect(131., 319., 251., 22.),
            false,
        );
        for f in [host, key, model] {
            let _: () = msg_send![f,setDelegate:d];
        }
        let _: () = msg_send![host,setNextKeyView:key];
        let _: () = msg_send![key,setNextKeyView:model];
        let fetch = pill(w, d, "拉取模型", 21, rect(394., 315., 104., 32.), false);
        let voice = group(w, rect(22., 80., 492., 205.));
        label(voice, "语音对话", rect(2., 171., 150., 23.), 14., true);
        card(voice, rect(0., 39., 492., 122.), wash(), 16., false);
        card(voice, rect(54., 99., 420., 0.5), line(), 0., false);
        let read = toggle(
            voice,
            d,
            "分句朗读",
            "收到完整句子后开始播放",
            108.,
            "speaker.wave.2.fill",
        );
        let duplex = toggle(
            voice,
            d,
            "允许语音打断",
            "朗读时继续听写，建议佩戴耳机",
            47.,
            "waveform",
        );
        let _: () = msg_send![read,setTag:19isize];
        let _: () = msg_send![duplex,setTag:20isize];
        symbol(voice, "lock.fill", rect(3., 9., 12., 14.), muted());
        label(
            voice,
            "密钥保存在此 Mac 的钥匙串中",
            rect(22., 6., 443., 19.),
            12.,
            false,
        );
        let catalog = Catalog::build(w, d);
        card(w, rect(22., 70., 492., 0.5), line(), 0., false);
        let test = pill(w, d, "测试连接", 8, rect(22., 18., 104., 36.), false);
        let tip = label(w, "", rect(138., 24., 256., 23.), 12., false);
        let _: () = msg_send![tip,setLineBreakMode:4usize];
        pill(w, d, "使用", 7, rect(403., 17., 111., 38.), true);
        let mut form = Self {
            view: w,
            voice,
            catalog,
            fetch,
            preset,
            host,
            key,
            model,
            preview,
            tip,
            test,
            read,
            duplex,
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
                let v: isize = msg_send![defaults(),integerForKey:&*ns("duplex")];
                v == 1
            },
        };
        form.reset(p);
        form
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
        self.feedback("", msg_send![class!(NSColor), secondaryLabelColor]);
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
                set(self.key, "");
                self.feedback(
                    "地址已修改，请重新填写密钥",
                    msg_send![class!(NSColor), secondaryLabelColor],
                );
            }
            self.update_preview()
        }
    }
    unsafe fn fill(&mut self, host: &str, model: &str) {
        self.invalidate();
        self.close_list();
        set(self.key, "");
        set(self.host, host);
        set(self.model, model);
        self.last_model = model.into();
        self.update_preview()
    }
    pub unsafe fn reset(&mut self, p: &Profile) {
        self.fill(&p.host, &p.model);
        let _: () = msg_send![self.read,setState:self.speak_enabled as isize];
        let _: () = msg_send![self.duplex,setState:self.duplex_enabled as isize];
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
                form.feedback("已勾选 · 点击使用生效", muted());
                return;
            }
            19 | 20 => {
                let read: isize = msg_send![form.read, state];
                let duplex: isize = msg_send![form.duplex, state];
                if tag == 19 && read == 0 {
                    let _: () = msg_send![form.duplex,setState:0isize];
                }
                if tag == 20 && duplex == 1 {
                    let _: () = msg_send![form.read,setState:1isize];
                }
                return;
            }
            _ => {}
        }
        form.invalidate();
        let id = form.revision;
        let model = text(form.model);
        let p = match Profile::new(&text(form.host), if tag == 21 { "catalog" } else { &model }) {
            Ok(p) => p,
            Err(e) => return form.finish(id, Err(e)),
        };
        let key = text(form.key).trim().to_owned();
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
        for (name, switch) in [("speak", form.read), ("duplex", form.duplex)] {
            let state: isize = msg_send![switch, state];
            let _: () = msg_send![d,setInteger:state,forKey:&*ns(name)];
        }
        let speak: isize = msg_send![form.read, state];
        let duplex: isize = msg_send![form.duplex, state];
        form.speak_enabled = speak == 1;
        form.duplex_enabled = duplex == 1;
        if self.profile.url != p.url || self.profile.model != p.model {
            self.cancel_request();
            self.session.reset();
            self.last_label = None;
            let _: () = msg_send![self.log,setString:&*ns("")];
        }
        self.profile = p;
        set(self.settings.key, "");
        self.settings.close_list();
        let _: () = msg_send![d,setBool:Bool::YES,forKey:&*ns("useIsland")];
        self.switch_surface(Surface::Mini);
        set(
            self.status,
            &format!("已保存 · {} · {}", self.profile.name(), self.profile.model),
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
        assert!(text(self.key).is_empty());
        let old = self.revision;
        set(self.key, "temporary-demo-key");
        self.fill("https://gateway.example/v1", "test");
        assert_eq!(text(self.key), "");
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
        println!("settings: paging, search, selection, scoped key and stale response verified");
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
