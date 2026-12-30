// [INPUT]: 控件标签和用户操作。
// [OUTPUT]: 分发按钮动作及批量任务。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
    // Attach usage, model and elapsed time to the answer that just finished
    // and refresh the session summary line.
    pub(super) unsafe fn finish_turn(&mut self) {
        if self.demo.active {
            self.transcript.borrow_mut().stop_busy();
            return;
        }
        let prompt = std::mem::take(&mut self.run_prompt);
        let completion = std::mem::take(&mut self.run_completion);
        let secs = self.start.elapsed().as_secs_f64();
        let model = self.profile.model.clone();
        self.transcript
            .borrow_mut()
            .finish_answer(&model, prompt, completion, secs);
        self.remember_item(Item::Usage(model, prompt, completion, secs));
        if self.mic_on {
            self.attention.refresh(self.attention_clock.elapsed());
            self.last_input = Instant::now();
        }
    }
    // Text-driven end-to-end verification: submit real desktop commands one
    // by one through the normal pipeline, pump both runloops, and write a
    // per-command report plus the in-app log to `out`. Launched via `open
    // --args --run <file> <task>…` so the process keeps its TCC grants.
    pub(super) unsafe fn run_tasks(&mut self, out: &std::path::Path, tasks: &[String]) {
        use std::fmt::Write;
        self.headless = true;
        self.settings.speak_enabled = false;
        self.session.reset();
        self.conversation.session.reset();
        self.last_reply = None;
        self.last_action = None;
        self.last_calculation = None;
        self.last_turn_was_conversation = false;
        self.last_search = None;
        self.last_utterance = None;
        self.clear_log();
        let mut report = String::new();
        for task in tasks {
            let _ = writeln!(report, "== 任务 {task}");
            let begin = Instant::now();
            self.submit(task.clone());
            let start = Instant::now();
            while (self.job.is_some()
                || self.switching.is_some()
                || self.conversation.session.busy
                || self.session.busy)
                && start.elapsed().as_secs() < 60
            {
                let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
                let until: Obj = msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: 0.01f64];
                let _: () = msg_send![run, runUntilDate:until];
                self.tick();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if self.job.is_some() || self.switching.is_some() || self.conversation.session.busy || self.session.busy {
                self.stop();
                let _ = writeln!(report, "   超时60s · 状态「{}」", text(self.status));
            } else {
                let _ = writeln!(
                    report,
                    "   用时{}ms 「{}」",
                    begin.elapsed().as_millis(),
                    text(self.status)
                );
            }
            if let Some((_, label)) = &self.last_label {
                let _ = writeln!(report, "   定位: {label}");
            }
            self.last_label = None;
            if let Some(reply) = self.last_reply.take() {
                let _ = writeln!(report, "   回复: {}", reply.trim());
            }
        }
        let log: *const NSString = msg_send![self.log, string];
        let _ = writeln!(report, "== 应用日志\n{}", (*log).to_string());
        let _ = std::fs::write(out, &report);
        println!("{report}");
        std::process::exit(0);
    }
    pub(super) unsafe fn local_answer(&mut self, answer: &str) {
        self.last_utterance = None;
        self.last_turn_was_conversation = false;
        self.show_answer(answer);
        let secs = self.start.elapsed().as_secs_f64();
        let model = self.profile.model.clone();
        self.transcript.borrow_mut().finish_local(&model, secs);
        self.remember_item(Item::Usage(model, 0, 0, secs));
    }
    pub(super) unsafe fn show_answer(&mut self, answer: &str) {
        self.show_labeled_answer("Oriwake", answer);
    }
    pub(super) unsafe fn show_labeled_answer(&mut self, label: &str, answer: &str) {
        self.add(label, answer);
        self.last_reply = Some(answer.to_string());
        if self.settings.speak_enabled {
            self.feed_reply(answer, true)
        }
        set(self.status, "已回答 · 可以继续追问");
        self.doubao_complete_tool();
    }
    pub(super) unsafe fn toggle_activity(&mut self, tag: isize) {
        if tag >= 0 {
            self.transcript.borrow_mut().toggle(tag as usize);
        }
    }
    pub(super) unsafe fn copy_answer(&mut self, tag: isize) {
        if tag >= 0 {
            self.transcript.borrow_mut().copy_answer(tag as usize);
        }
    }
    pub(super) unsafe fn reset_copy(&mut self, tag: isize) {
        if tag >= 0 {
            self.transcript.borrow_mut().reset_copy(tag as usize);
        }
    }
    pub(super) unsafe fn handle(&mut self, tag: isize) {
        match tag {
            801..=865 => self.task_command(tag),
            1 => {
                self.attention.open(self.attention_clock.elapsed());
                let s = text(self.entry);
                self.utterance = None;
                self.final_utterance = false;
                set(self.entry, "");
                self.submit(s);
                // Typing does not revoke the user's listening choice. Renew
                // recognition so a late final cannot submit the same draft.
                self.resume_mic();
            }
            42 | 43 => self.choose_option(tag),
            30..=38 => self.access_action(tag),
            17 if self.guided.is_some() => self.pause_guided(!self.guided_paused()),
            17 => {
                if self.suspended.is_some() {
                    self.resume()
                } else {
                    self.takeover("已手动让出控制")
                }
            }
            16 => self.toggle_compact(),
            14 => self.toggle_demo(!self.demo.active),
            15 => set(self.demo.result, "预览完成"),
            2 => self.stop_task(),
            3 => {
                if self.island.state == Surface::Config {
                    return;
                }
                if self.demo.active {
                    self.toggle_demo(false)
                }
                if self.job.is_some() {
                    return set(self.status, "请先结束当前任务再打开设置");
                }
                if self.mic_on {
                    self.handle(4)
                }
                self.island.back = self.island.state;
                self.settings.reset(&self.profile);
                self.switch_surface(Surface::Config);
            }
            4 => {
                if !self.mic_on && permissions::mic_denied() {
                    return self.show_access(Some(permissions::Pending::Mic));
                }
                if self.resume_voice.is_some() {
                    self.interrupt_playback();
                    if self.mic_on {
                        self.resume_mic()
                    }
                    set(self.status, "已打断朗读");
                    return;
                }
                self.mic += 1;
                self.save_unfinished();
                self.voice = None;
                self.doubao_reset();
                self.mic_on = !self.mic_on;
                if self.mic_on {
                    self.attention.open(self.attention_clock.elapsed());
                    self.last_input = Instant::now();
                    self.reader.stop();
                    if self.settings.doubao_enabled() {
                        if crate::realtime::doubao::stored_key().is_some() {
                            set(self.status, "连接豆包实时语音…");
                            voice::authorize_doubao(self.tx.clone(), self.mic)
                        } else {
                            set(self.status, "未配置豆包 API Key · 改用系统听写");
                            voice::authorize(self.tx.clone(), self.mic)
                        }
                    } else {
                        set(self.status, "开启中文听写…");
                        voice::authorize(self.tx.clone(), self.mic)
                    }
                } else {
                    self.attention.reset();
                    set(self.status, "麦克风已关闭")
                }
            }
            5 => {
                if !self.capture.is_requested() && !video::allowed() {
                    return self.show_access(Some(permissions::Pending::Video));
                }
                if self.demo.active {
                    return set(self.status, "请先退出练习，再开启屏幕感知");
                }
                if self.restart_after_read {
                    self.resume_mic();
                }
                if self.capture.owner() == Some(video::CaptureOwner::Task) {
                    self.cancel_request();
                    return set(self.status, "已停止看屏协作");
                }
                if self.capture.is_requested() {
                    self.stop_all_capture();
                    set(self.status, "已停止感知")
                } else {
                    self.cancel_request();
                    set(self.status, "准备主屏视频流…");
                    self.begin_capture(video::CaptureOwner::User);
                }
            }
            6..=8 | 18..=25 | 40..=49 | 77 | 78 | settings::OPEN_DOUBAO_ACTIVATION | 100..=103 => self.configure(tag),
            9 | 50..=75 => {
                if let Err(e) = self.history_action(tag) {
                    self.history_error(&e)
                }
            }
            10 if self.terminal_review() => self.confirm_example(),
            10 => {
                if self.approval_pending() {
                    self.resume()
                } else {
                    set(self.status, "当前没有等待确认的操作");
                }
            }
            11 => {
                self.remember_position();
                self.stop();
                let app: Obj = msg_send![class!(NSApplication), sharedApplication];
                let _: () = msg_send![app,terminate:NIL];
            }
            12 => {
                self.remember_position();
                let _: () = msg_send![self.w,orderOut:NIL];
            }
            _ => {}
        }
    }
}
