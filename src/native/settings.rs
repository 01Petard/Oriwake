// [INPUT]: NSUserDefaults、Profile和模型列表。
// [OUTPUT]: 同步四页设置、语音模式和模型选项。
// [POS]: 由 ui 构建，响应 actions 的设置事件。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
use super::{catalog::Catalog, island::*};
use crate::services::connection::{CUSTOM, PROVIDERS, endpoint};

const SIDEBAR: f64 = 140.;
pub(super) const OPEN_DOUBAO_ACTIVATION: isize = 76;
const DOUBAO_ACTIVATION_URL: &str = "https://console.volcengine.com/speech/new/experience/asr?projectName=default";

// A field filled only with asterisks mirrors the on-screen key mask and
// never counts as a typed secret.
fn is_mask(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c == '*')
}

pub(super) struct Settings {
    pub view: Obj,
    pages: [Obj; 4],
    pub(super) pin: Obj,
    tab_bgs: [Obj; 4],
    tabs: [Obj; 4],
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
    restore_effort(Profile::restore(index, saved_text("apiHost"), saved_text("model")))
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
    dispatch(|a| a.show_window(a.island.state));
    Bool::YES
}
unsafe extern "C-unwind" fn terminate(_: &AnyObject, _: Sel, _: Obj) {
    dispatch(|a| a.remember_position());
}
pub(super) unsafe fn register(b: &mut ClassBuilder) {
    b.add_method(
        sel!(applicationWillTerminate:),
        terminate as unsafe extern "C-unwind" fn(_, _, _),
    );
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
    pub(super) fn showing_auth(&self) -> bool {
        self.tab == 3
    }
    pub(super) unsafe fn show_tab(&mut self, tab: usize) {
        let tab = tab.min(3);
        self.tab = tab;
        let _: () = msg_send![self.pin,setState:task_menu::pinned() as isize];
        for i in 0..self.pages.len() {
            hide(self.pages[i], i != tab);
            hide(self.tab_bgs[i], i != tab);
            let _: () = msg_send![self.tabs[i],setContentTintColor:if i == tab { ink() } else { muted() }];
            typeface(self.tabs[i], 14., if i == tab { 0.42 } else { 0.18 });
        }
    }
    pub(super) unsafe fn apply_access(&mut self, s: &super::permissions::Snapshot) {
        set(self.auth_hint, &s.hint);
        let warn = s.restart || s.pending_restart.iter().any(|p| *p);
        let _: () = msg_send![self.auth_hint,setTextColor:if warn { rgb(196, 122, 18) } else { muted() }];
        for (i, button) in self.auth_buttons.iter().take(3).enumerate() {
            let _: () = msg_send![*button,setTitle:&*ns(&s.titles[i])];
            let _: () = msg_send![*button,setContentTintColor:super::permissions::tone_color(s.tones[i])];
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
        glyph(self.eye, "eye", "查看密钥", 14., muted());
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
                glyph(self.eye, "eye.slash", "隐藏密钥", 14., muted());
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
            return self.feedback("暂无可复制的密钥", msg_send![class!(NSColor), systemOrangeColor]);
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
    const DOUBAO_TIP: &'static str = "双工通话会将麦克风音频发送至豆包。密钥保存在本机钥匙串。";
    pub unsafe fn reset(&mut self, p: &Profile) {
        self.fill(&p.host, &p.model);
        let _: () = msg_send![self.read,setState:self.speak_enabled as isize];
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
        self.doubao_feedback(Self::DOUBAO_TIP, msg_send![class!(NSColor), secondaryLabelColor]);
        self.show_tab(1);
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
impl Settings {
    pub(super) unsafe fn smoke(&mut self) {
        let gateway = Profile::preset(3);
        self.fill(&gateway.host, &gateway.model);
        assert_eq!(text(self.preview), "POST  http://127.0.0.1:8777/v1/chat/completions");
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
        assert_eq!(text(self.preview), "POST  https://gateway.example/v1/chat/completions");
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
        self.show_tab(3);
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
        // 语音对话卡片：豆包双工与系统听写面板互斥切换。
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
        println!("settings: paging, search, selection, scoped key, voice engine switch and stale response verified");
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
            let _: () = msg_send![defaults(),setObject:&*ns(&json),forKey:&*ns(&format!("models:{url}"))];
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
        let _: () = msg_send![ui.model,setFrame:rect(160.,26.,w,30.)];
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

mod build;
mod configure;
