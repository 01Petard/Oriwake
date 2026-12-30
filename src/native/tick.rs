// [INPUT]: UiSender投递的事件。
// [OUTPUT]: 核对任务身份并刷新语音、阶段和队列状态。
// [POS]: 由 native/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
    pub(super) unsafe fn tick(&mut self) {
        self.run_channel_tick();
        self.archive.tick();
        self.transcript
            .borrow_mut()
            .tick_busy(self.start.elapsed().as_secs_f64());
        if self.island.state == Surface::Config {
            self.settings.sync_fields();
            if self.settings.showing_auth()
                && let Some(s) = self.access.probe()
            {
                self.settings.apply_access(&s);
            }
        }
        self.access.refresh();
        let pid = active();
        self.check_switch(pid);
        if self.run_channel.is_none()
            && self.switching.is_none()
            && pid > 0
            && pid != std::process::id() as i32
            && pid != self.pid
        {
            self.pid = pid;
            self.last_label = None;
            if (self.job.is_some() || self.suspended.is_some())
                && !self.demo.active
                && !self.job.as_ref().is_some_and(|j| j.agent)
            {
                self.cancel_request();
                set(self.status, "已切换应用，取消桌面任务")
            } else if !self.demo.active {
                self.clear_target();
            }
        }
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Event::Resource(id, token, resource, lease, reply)
                    if id == self.session.revision
                        && self.job.is_some()
                        && token.check().is_ok()
                        && token.lease_is_current(lease).unwrap_or(false) =>
                {
                    if let navigation::Resource::Document(path) | navigation::Resource::Workbook(path) = &resource
                        && path.is_file()
                    {
                        self.remember_item(Item::File(path.clone()));
                    }
                    if let Err(e) = self.open_resource(resource, token, lease, reply.clone()) {
                        let _ = reply.send(Err(e.into()));
                    }
                }
                Event::Switch(id, token, name, launch, baidu_query, lease, reply)
                    if id == self.session.revision
                        && self.job.is_some()
                        && token.check().is_ok()
                        && token.lease_is_current(lease).unwrap_or(false) =>
                {
                    if let Err(e) = self.switch(&name, launch, baidu_query.as_deref(), token, lease, reply.clone()) {
                        let _ = reply.send(Err(e.into()));
                    }
                }
                Event::Practice(r) => self.demo.respond(r),
                Event::Plan(id, result) if id == self.session.revision => match result {
                    Ok(p) => self.review_plan(p),
                    Err(e) => self.complete(Err(e)),
                },
                Event::Phase(token, title)
                    if self.job.as_ref().is_some_and(|j| j.task_id == token.task_id()) && token.check().is_ok() =>
                {
                    self.phase = Some((title, Instant::now()));
                }
                Event::AgentLog(id, kind, detail) if id == self.session.revision && self.job.is_some() => {
                    if kind == "智能体 · 调用"
                        && let Some(query) = crate::services::research::logged_query(&detail)
                    {
                        self.last_search = Some(query);
                    }
                    self.add(&kind, &detail);
                    let busy = workflow::agent_activity(&kind, &detail, &mut self.agent_steps);
                    self.task_activity = busy.clone();
                    set(self.status, &busy);
                }
                Event::SessionCheckpoint(id, token, reply) => {
                    let result = if id == self.session.revision && token.check().is_ok() {
                        self.persist_session_context_result()
                    } else {
                        Err("已取消或任务已改变，未保存旧任务检查点".into())
                    };
                    let _ = reply.send(result);
                }
                Event::DoubaoRoute(turn, revision, result) => self.voice_route_decision(turn, revision, result),
                Event::InputDecision(generation, task, input, result) => {
                    self.input_decision(generation, task, input, result)
                }
                Event::ConversationDelta(id, delta) => self.conversation_delta(id, &delta),
                Event::ConversationReply(id, result) => self.finish_conversation(id, result),
                Event::Notice(id, n) if id == self.session.revision => self.notice(n),
                Event::ScopedNotice(id, token, n) if id == self.session.revision && token.check().is_ok() => {
                    self.notice(n)
                }
                Event::VerifiedCalculation(id, token, value)
                    if id == self.session.revision && token.accepts_verified_result() =>
                {
                    if let Some(job) = self.job.as_mut() {
                        job.verified_calculation = Some(value);
                    }
                }
                Event::AgentCapture(id, token, reply) if id == self.session.revision && token.check().is_ok() => {
                    self.agent_capture(token, reply)
                }
                Event::Resource(_, _, _, _, reply)
                | Event::Switch(_, _, _, _, _, _, reply)
                | Event::AgentCapture(_, _, reply) => {
                    let _ = reply.send(Err("已取消或意图已更新".into()));
                }
                Event::Usage(id, prompt, completion) if id == self.session.revision => {
                    self.run_prompt = prompt;
                    self.run_completion = completion;
                }
                Event::Completed(id, r) if id == self.session.revision => self.complete(r),
                Event::AgentCompleted(id, r) if id == self.session.revision => self.complete_agent(r),
                Event::Delta(id, d) if self.session.busy && id == self.session.revision => {
                    let tick_ms = self.guidance.controls.model_speed.model_tick_ms();
                    if tick_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(tick_ms));
                    }
                    if !self.streaming {
                        self.fragment("Oriwake\n", true);
                        self.streaming = true;
                        self.transcript.borrow_mut().begin_assistant();
                        set(
                            self.status,
                            &format!("正在生成 · 首段 {} ms · 可随时停止", self.start.elapsed().as_millis()),
                        )
                    }
                    self.append(&d);
                    self.transcript.borrow_mut().stream(&d);
                    if self.settings.speak_enabled {
                        self.feed_reply(&d, false);
                    }
                }
                Event::Escape => {
                    if self.esc.is_some_and(|t| t.elapsed().as_secs() < 1) {
                        self.stop();
                        self.esc = None
                    } else {
                        self.esc = Some(Instant::now())
                    }
                }
                Event::Hot => self.show_window(island::Surface::Chat),
                Event::Video(_id, token, result) => {
                    let current = self.capture.finish(token, result.is_ok());
                    match result {
                        Ok(handle) if current.is_some() => {
                            self.video = video::accept(handle, token);
                            if self.video.is_some() {
                                set(self.status, "感知已开启 · 看屏任务会发送至所选模型");
                                self.release_agent_capture(Ok(std::process::id() as i32));
                                if self.access.waiting_video {
                                    self.access.waiting_video = false;
                                    self.continue_access()
                                }
                            } else {
                                self.capture.stop_token(token);
                                let error = "屏幕采集已失效，请重新开启".to_owned();
                                self.release_agent_capture(Err(error.clone()));
                                set(self.status, &error);
                            }
                        }
                        // Stale successes still own a retained SCStream. accept
                        // stops and releases it without touching the new capture.
                        Ok(handle) => {
                            let _ = video::accept(handle, token);
                        }
                        Err(error) if current.is_some() => {
                            video::stop_token(token);
                            self.release_agent_capture(Err(error.into()));
                            if self.access.waiting_video {
                                self.access.waiting_video = false;
                            }
                            set(self.status, error)
                        }
                        // A stale failure cannot clear or replace the newer
                        // capture selected on the main thread. stop_token is
                        // generation-scoped, so it is safe to acknowledge.
                        Err(_) => video::stop_token(token),
                    }
                }
                Event::Auth(id, true) if id == self.mic && self.mic_on && self.voice.is_none() => {
                    let doubao_key = if self.settings.doubao_enabled() {
                        crate::realtime::doubao::stored_key()
                    } else {
                        None
                    };
                    if let Some(key) = doubao_key.filter(|k| !k.trim().is_empty()) {
                        match voice::listen_doubao(
                            self.tx.clone(),
                            id,
                            key,
                            self.settings.doubao_voice().to_owned(),
                            crate::realtime::doubao::INSTRUCTIONS.to_owned(),
                        ) {
                            Ok(v) => {
                                // 下行播放复用输入引擎（单引擎全双工），避免
                                // 双 AVAudioEngine 争抢音频会话导致输入 tap 停摆。
                                self.doubao_player.bind(v.engine_handle());
                                self.voice = Some(v);
                                set(self.status, "豆包实时语音连接中…");
                            }
                            Err(e) => self.speech_failure(e),
                        }
                    } else {
                        if self.settings.doubao_enabled() {
                            set(self.status, "未配置豆包 API Key · 改用系统听写");
                        }
                        match voice::listen(self.tx.clone(), id, self.duplex_requested()) {
                            Ok(v) => {
                                self.voice = Some(v);
                                self.listening()
                            }
                            Err(e) => self.speech_failure(e),
                        }
                    }
                }
                Event::Auth(id, false) if id == self.mic => {
                    self.speech_failure("请在隐私与安全性中允许麦克风");
                    self.show_access(Some(permissions::Pending::Mic))
                }
                Event::SpeechError(id, reason) if id == self.mic && !self.final_utterance => {
                    self.speech_failure(&reason)
                }
                Event::Speech(id, options, done) if id == self.mic && !self.final_utterance => {
                    let s = self.resolve_speech(&options);
                    let desktop_task = self.mic_on && (self.job.is_some() || self.suspended.is_some());
                    if desktop_task {
                        let addressed = crate::conversation::attention::invocation(&s);
                        let speaking = self.resume_voice.is_some() || self.playback.has_pending();
                        if !done {
                            let draft = addressed.unwrap_or(&s);
                            if !draft.is_empty()
                                && !self.playback.echo(&s)
                                && (!speaking || addressed.is_some())
                                && !crate::conversation::intent::is_ignorable(draft)
                            {
                                self.input_router.preview(draft);
                            }
                            continue;
                        }
                        self.input_router.finish_preview();
                        if speaking
                            && addressed.is_none()
                            && !self.voice.as_ref().is_some_and(|v| v.processed)
                            && !matches!(
                                s.trim_end_matches(['。', '！']),
                                "停止任务"
                                    | "停止"
                                    | "停"
                                    | "取消任务"
                                    | "强制终止"
                                    | "强制终止任务"
                                    | "强制停止"
                                    | "强制停止任务"
                                    | "暂停"
                                    | "继续"
                            )
                            && !crate::conversation::attention::silence(&s)
                        {
                            self.resume_mic();
                            continue;
                        }
                    }
                    if self.mic_on
                        && !desktop_task
                        && self.attention.awaiting_invocation()
                        && crate::conversation::attention::invocation(&s).is_none()
                    {
                        if done {
                            self.resume_mic();
                        }
                        continue;
                    }
                    if s.trim().is_empty() {
                        if done {
                            if self.utterance.is_some() {
                                self.save_unfinished();
                                set(self.status, "未听清 · 已保留草稿，请重说");
                            }
                            self.resume_mic();
                        }
                        continue;
                    }
                    if voice::speech_fragment(&s) && !self.accept_short_reply(&s) {
                        if done {
                            self.discard_fragment();
                        }
                        continue;
                    }
                    // Filler and backchannels never interrupt a task, start a
                    // reply, or reach the model.
                    if crate::conversation::intent::is_ignorable(&s) {
                        if done {
                            let status = if self.job.is_some() || self.suspended.is_some() || self.session.busy {
                                "已忽略 · 杂音，任务继续"
                            } else {
                                "正在听 · 可以继续说"
                            };
                            self.discard_noise(status);
                        }
                        continue;
                    }
                    if self.voice.as_ref().is_some_and(|v| v.processed)
                        && (self.resume_voice.is_some()
                            || self.echo_tail.is_some_and(|t| t.elapsed().as_millis() < 900))
                        && self.playback.echo(&s)
                    {
                        if done {
                            self.discard_noise("正在听 · 可以继续说");
                        }
                        continue;
                    }
                    let s = if self.mic_on {
                        // While the speaker is active, wait for an actual complete
                        // non-echo utterance before interrupting playback.
                        if !done
                            && (self.resume_voice.is_some() || self.playback.has_pending())
                            && crate::conversation::attention::invocation(&s).is_none()
                        {
                            continue;
                        }
                        if done && self.voice.as_ref().is_some_and(|v| v.processed) {
                            self.attention.end_utterance();
                        }
                        let speech = if desktop_task {
                            crate::conversation::attention::hear_during_task(&s, done)
                        } else {
                            self.attention.hear(
                                &s,
                                self.attention_clock.elapsed(),
                                (self.resume_voice.is_some() || self.playback.has_pending())
                                    && !(done && self.voice.as_ref().is_some_and(|v| v.processed)),
                                done,
                            )
                        };
                        match speech {
                            crate::conversation::attention::Speech::Ignore => {
                                if done {
                                    self.resume_mic();
                                }
                                continue;
                            }
                            command @ (crate::conversation::attention::Speech::Wake
                            | crate::conversation::attention::Speech::Silence) => {
                                self.last_input = Instant::now();
                                self.cancel_conversation();
                                self.interrupt_playback();
                                if done {
                                    self.resume_mic();
                                }
                                set(
                                    self.status,
                                    if desktop_task {
                                        match command {
                                            crate::conversation::attention::Speech::Wake => {
                                                "请直接说完整指令，例如「整理成 Excel」"
                                            }
                                            _ => "已停止朗读 · 当前任务继续执行",
                                        }
                                    } else {
                                        "正在听 · 可以继续说"
                                    },
                                );
                                continue;
                            }
                            crate::conversation::attention::Speech::Text(text) => text,
                        }
                    } else {
                        s
                    };
                    if desktop_task && !input_router::directed_speech(&s) {
                        self.resume_mic();
                        continue;
                    }
                    // 确认是指令后才打断并行问答。

                    if self.conversation.session.busy {
                        self.cancel_conversation();
                    }
                    let utterance = self.duplex.open(&s);
                    if self.duplex.admit(&utterance, false) == crate::realtime::Decision::PauseReply {
                        self.interrupt_playback();
                    }
                    self.last_input = Instant::now();
                    self.show_transcript(s, done);
                }
                Event::Doubao(id, ev) if id == self.mic => self.doubao_event(ev),
                Event::Models(id, r) => {
                    self.settings.cache_models(id, &r);
                    self.island.last_title.clear();
                    self.settings.loaded(id, r);
                }
                Event::Test(id, r) => self.settings.finish(id, r),
                Event::Reply(id, r) if self.session.revision == id => match r {
                    Ok(s) => {
                        if self.session.finish(id, &s) {
                            if self.settings.speak_enabled && !self.doubao_live() {
                                self.feed_reply(if self.streaming { "" } else { &s }, true)
                            }
                            if self.streaming {
                                self.append("\n\n");
                                self.streaming = false;
                                self.transcript.borrow_mut().finish_stream();
                                self.remember_item(Item::Line("Oriwake".into(), s.clone()));
                                self.last_reply = Some(s.clone());
                            } else {
                                self.add("Oriwake", &s);
                                self.last_reply = Some(s.clone());
                            }
                            self.finish_turn();
                            set(self.status, "已回答 · 可以继续追问");
                        }
                    }
                    Err(e) => {
                        self.cancel_request();
                        set(self.status, &e)
                    }
                },
                _ => {}
            }
        }
        if self.utterance.as_ref().is_some_and(|draft| {
            self.final_utterance || self.voice.is_some() && voice::draft_timed_out(draft.changed.elapsed().as_millis())
        }) {
            self.commit_transcript();
        }
        if !self.mic_on {
            self.input_router.finish_preview()
        }
        self.input_tick();
        self.playback_tick();
        self.doubao_tick();
        if self.mic_on
            && self.last_input.elapsed().as_secs() >= 180
            && self.job.is_none()
            && !self.session.busy
            && !self.conversation.session.busy
            && self.resume_voice.is_none()
            && !self.playback.has_pending()
        {
            self.pause();
            set(self.status, "已闲置 3 分钟，关闭麦克风")
        }

        if self.query.is_none() && self.job.is_none() && self.marker.is_some_and(|t| t.elapsed().as_secs() >= 5) {
            self.clear_target();
        }
        if let Some(t) = self.query {
            if t.elapsed().as_secs() >= 5 {
                let seen = self.marker.is_some();
                self.clear_target();
                set(
                    self.status,
                    if seen {
                        "标注已结束"
                    } else {
                        "没有找到唯一文字"
                    },
                );
            } else if let Some(hit) = video::take_hit() {
                if let Some(b) = hit {
                    let frame = screen_frame();
                    self.mark(rect(
                        frame.origin.x + b.origin.x * frame.size.width - 4.,
                        frame.origin.y + b.origin.y * frame.size.height - 4.,
                        b.size.width * frame.size.width + 8.,
                        b.size.height * frame.size.height + 8.,
                    ));
                    set(self.status, "正在跟踪文字 · 只标注，不点击");
                } else if self.marker.take().is_some() {
                    let _: () = msg_send![self.overlay,orderOut:NIL];
                    set(self.status, "目标消失或重名 · 重新查找中");
                }
            }
        }
        self.meter_tick();
        self.track_position();
        self.route_tick();
        self.guided_tick();
        self.advance_queue();
        if self.refreshed.is_some_and(|t| t.elapsed().as_millis() < 150) {
            return;
        }
        self.refreshed = Some(Instant::now());
        if let Some(job) = &self.job {
            if let Some((_, seconds)) = self.input_router.current() {
                let state = if self.input_router.waiting_for_user() {
                    "任务继续 · 有待确认的补充"
                } else {
                    "正在分流 · 任务继续"
                };
                set(self.status, &format!("{state} · {seconds} 秒"));
            } else if let Some((phase, start)) = self.phase {
                let seconds = start.elapsed().as_secs();
                let q = self.session.queued();
                let queue = if q > 0 {
                    format!(" · 排队 {q}")
                } else {
                    String::new()
                };
                set(
                    self.status,
                    &format!("目标 v{} · {phase} · {seconds} 秒{queue}", job.cancel.revision()),
                );
            }
        }
        self.refresh_surface();
        self.update_tray();
    }
}
