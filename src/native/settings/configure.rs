// [INPUT]: 表单事件和钥匙串接口。
// [OUTPUT]: 测试连接并保存模型及语音选择。
// [POS]: 由 native/settings.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
    pub(in crate::native) unsafe fn configure(&mut self, tag: isize) {
        let form = &mut self.settings;
        form.sync_fields();
        match tag {
            6 => return form.select(&self.profile),
            40 | 41 | 77 | 78 => {
                let tab = match tag {
                    40 => 1,
                    41 => 3,
                    78 => 2,
                    _ => 0,
                };
                form.show_tab(tab);
                if tab == 3 {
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
                form.doubao_feedback("正在连接豆包实时语音…", msg_send![class!(NSColor), secondaryLabelColor]);
                form.pending = Some(crate::services::model::spawn(async move {
                    let r = tokio::task::spawn_blocking(move || crate::realtime::doubao::test_connection(&key, &voice))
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
            Err(e) => {
                form.show_tab(1);
                return form.finish(id, Err(e));
            }
        };
        // All-asterisk text only mirrors the on-screen mask; treat it as empty.
        let key = match text(form.key).trim() {
            typed if is_mask(typed) => String::new(),
            typed => typed.to_owned(),
        };
        if key.chars().any(char::is_control) {
            form.show_tab(1);
            return form.finish(id, Err("请检查 API Key 格式".into()));
        }
        if tag == 21 {
            form.close_list();
            let tx = self.tx.clone();
            let _: () = msg_send![form.fetch,setEnabled:Bool::NO];
            let _: () = msg_send![form.fetch,setTitle:&*ns("拉取中…")];
            form.feedback("正在获取模型列表…", muted());
            form.pending = Some(crate::services::model::spawn(async move {
                let result = p.models((!key.is_empty()).then_some(key)).await;
                let _ = tx.send(Event::Models(id, result));
            }));
            return;
        }
        if tag == 8 {
            let tx = self.tx.clone();
            let _: () = msg_send![form.test,setEnabled:Bool::NO];
            form.feedback("正在连接…", msg_send![class!(NSColor), secondaryLabelColor]);
            form.pending = Some(crate::services::model::spawn(async move {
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
            form.show_tab(1);
            return form.finish(id, Err(e));
        }
        let d = defaults();
        for (name, value) in [("apiHost", &p.host), ("model", &p.model)] {
            let _: () = msg_send![d,setObject:&*ns(value),forKey:&*ns(name)];
        }
        for (name, switch) in [("speak", form.read), ("bargeIn", form.duplex)] {
            let state: isize = msg_send![switch, state];
            let _: () = msg_send![d,setInteger:state,forKey:&*ns(name)];
        }
        let speak: isize = msg_send![form.read, state];
        let duplex: isize = msg_send![form.duplex, state];
        form.speak_enabled = speak == 1;
        form.duplex_enabled = duplex == 1;
        // 语音对话引擎：系统听写 / 豆包端到端实时语音。
        let voice_engine: isize = msg_send![form.voice_engine, indexOfSelectedItem];
        let doubao_on = voice_engine == 1;
        let typed_key = text(form.doubao_key).trim().to_owned();
        let typed_key = if is_mask(&typed_key) { String::new() } else { typed_key };
        if !typed_key.is_empty()
            && let Err(e) = crate::realtime::doubao::save_key(&typed_key)
        {
            form.show_tab(2);
            return form.doubao_feedback(&e, msg_send![class!(NSColor), systemRedColor]);
        }
        if doubao_on && crate::realtime::doubao::stored_key().is_none() {
            form.show_tab(2);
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
        let _: () = msg_send![d,setObject:&*ns(if doubao_on {"doubao"} else {"system"}),forKey:&*ns("voiceEngine")];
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
                    "语音：系统听写"
                }
            ),
        );
    }
}
