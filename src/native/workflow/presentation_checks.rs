// [INPUT]: 合成听写事件与任务状态。
// [OUTPUT]: 验证语音接续、任务控制与模拟播放器读回。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
    pub(in crate::native) unsafe fn check_guided(&mut self) {
        self.settings.speak_enabled = false;
        self.headless = true;
        self.submit("在终端写个 Hello World 并编译运行".into());
        assert!(self.terminal_review());
        self.submit("别念了".into());
        assert!(self.terminal_review() && !self.input_router.busy());
        self.submit("还有个想法".into());
        assert!(self.input_router.waiting_for_user());
        self.handle(10);
        assert!(self.terminal_review());
        self.handle(813);
        assert!(!self.input_router.busy());
        self.submit("换成 C++".into());
        let job = self.job.as_ref().unwrap();
        assert_eq!(job.cancel.revision(), 2);
        self.submit("做完再打开计算器".into());
        self.submit("然后打开日历".into());
        assert_eq!(self.session.queued(), 2);
        self.handle(851);
        assert!(self.session.queued_items().next().unwrap().contains("日历"));
        self.handle(17);
        assert!(self.guided_paused());
        self.handle(10);
        assert!(self.terminal_review());
        self.handle(17);
        self.handle(2);
        self.tick();
        assert!(self.session.queue_held && self.job.is_none());
        self.session.clear_queue();
        self.install_tray();
        self.update_tray();
        let menu: Obj = msg_send![self.tray, menu];
        self.populate_menu(menu);
        let count: isize = msg_send![menu, numberOfItems];
        assert!(count >= 7);
        let mut p = player::Player::new(player::Site::Youtube);
        p.fixture();
        self.player = Some(p);
        self.submit("进度条拉到 01:30".into());
        assert!(self.guided.is_some());
        self.submit("改到两分十秒".into());
        self.submit("暂停".into());
        assert!(self.guided_paused());
        self.submit("继续".into());
        assert!(!self.guided_paused());
        self.submit("还有个想法".into());
        assert!(self.input_router.waiting_for_user());
        assert!(self.job.as_ref().unwrap().cancel.check_write().is_ok());
        let start = Instant::now();
        while self.job.is_some() && start.elapsed().as_secs() < 12 {
            let run: Obj = msg_send![class!(NSRunLoop), currentRunLoop];
            let until: Obj = msg_send![class!(NSDate),dateWithTimeIntervalSinceNow:0.025f64];
            let _: () = msg_send![run,runUntilDate:until];
            self.tick();
        }
        println!("播放器验收 · {:?} · {}", self.last_reply, text(self.status));
        assert!(self.job.is_none() && self.last_reply.as_deref().is_some_and(|s| s.contains("130.")));
        let journal = self.session.journal();
        let state = journal.task(journal.largest_task_id().unwrap()).unwrap();
        assert!(state.ended && !state.pending && !state.in_flight && state.goal.contains("两分十秒"));
        self.submit("跳到一半".into());
        assert!(self.guided.is_some());
        self.handle(2);
        assert!(self.job.is_none() && self.player.is_none());
        println!("任务窗口、编译确认、顺序、暂停、取消、模拟媒体时钟读回通过");
    }
    pub(in crate::native) unsafe fn check_voice_continuation(&mut self) {
        self.headless = true;
        self.settings.speak_enabled = false;
        self.mic_on = true;
        self.attention.open(self.attention_clock.elapsed());
        self.clear_log();
        self.session.reset();
        self.begin_job();
        let (tx, rx) = mpsc::channel();
        let job = self.job.as_mut().unwrap();
        job.agent = true;
        job.goal = Some("搜索明天天气，写入当前 Excel".into());
        job.inbox = Some(tx);
        let token = job.cancel.clone();
        let revision = self.session.revision;
        let started = self.start;
        for done in [false, true] {
            self.tx.send(Event::Speech(self.mic, vec!["车".into()], done)).unwrap();
            self.tick();
            assert!(self.job.is_some() && self.utterance.is_none());
            assert_eq!(self.session.revision, revision);
        }
        // Background chatter stays out even during playback.
        self.resume_voice = Some(Instant::now());
        for words in ["不是手玩的杂音", "算了", "今天天气真好"] {
            for done in [false, true] {
                self.tx.send(Event::Speech(self.mic, vec![words.into()], done)).unwrap();
                self.tick();
                assert!(self.resume_voice.is_some() && self.utterance.is_none());
                assert!(text(self.entry).is_empty() && rx.try_recv().is_err());
                assert_eq!(self.session.queued(), 0);
            }
        }
        assert!(self.job.is_some() && token.check().is_ok());
        // Pressing the mic button during playback is barge-in only.
        self.resume_voice = Some(Instant::now());
        self.handle(4);
        assert!(self.resume_voice.is_none() && self.job.is_some() && token.check().is_ok());
        // A follow-up during a task needs no wake prefix: the partial stays
        // visible without blocking, the final goes straight to the running task.
        self.tx
            .send(Event::Speech(self.mic, vec!["整理成".into()], false))
            .unwrap();
        self.tick();
        assert!(self.job.is_some() && self.utterance.is_none());
        assert_eq!(self.input_router.partial(), Some("整理成"));
        assert!(token.check_write().is_ok() && rx.try_recv().is_err());
        self.tx
            .send(Event::Speech(self.mic, vec!["整理成 Excel".into()], true))
            .unwrap();
        self.tick();
        assert_eq!(rx.try_recv().unwrap(), "整理成 Excel");
        assert!(self.job.is_some() && token.check().is_ok());
        assert_eq!(self.session.revision, revision);
        assert_eq!(self.start, started);
        self.tx.send(Event::Speech(self.mic, vec!["嗯".into()], true)).unwrap();
        self.tick();
        assert!(self.job.is_some() && rx.try_recv().is_err());
        self.tx
            .send(Event::Speech(self.mic, vec!["不对，应该是北京".into()], true))
            .unwrap();
        self.tick();
        assert_eq!(rx.try_recv().unwrap(), "不对，应该是北京");
        assert!(self.job.is_some() && token.check().is_ok());
        // Background research leaves the user's mouse and keyboard available.
        self.job
            .as_mut()
            .unwrap()
            .desktop_active
            .store(false, Ordering::Release);
        self.moving(8., 0.);
        self.passive_input("检测到滚轮操作");
        assert!(self.job.is_some() && token.check().is_ok());
        assert_eq!(self.session.revision, revision);
        for words in ["算了", "等等", "改成", "今天天气真好"] {
            self.tx.send(Event::Speech(self.mic, vec![words.into()], true)).unwrap();
            self.tick();
            assert!(
                token.check_write().is_ok() && self.job.is_some() && !self.input_router.busy(),
                "{words}"
            );
            assert!(rx.try_recv().is_err() && self.session.queued() == 0);
        }
        self.tx
            .send(Event::Speech(self.mic, vec!["打开计算器".into()], true))
            .unwrap();
        self.tick();
        assert!(self.job.is_some() && self.session.queued() == 1 && token.check_write().is_ok());
        self.tx
            .send(Event::Speech(self.mic, vec!["停止任务".into()], true))
            .unwrap();
        self.tick();
        assert!(self.job.is_none() && token.check().is_err());
        assert_eq!(self.session.queued(), 1);
        assert!(self.session.queue_held);
        self.session.clear_queue();
        for result in [Ok("测试任务完成".into()), Err("测试任务阻塞".into())] {
            self.attention.open(self.attention_clock.elapsed());
            self.begin_job();
            self.complete(result);
            assert!(!self.attention.awaiting_invocation());
            self.last_reply = None;
            self.tx
                .send(Event::Speech(self.mic, vec!["重新规划".into()], true))
                .unwrap();
            self.tick();
            assert!(self.job.is_none() && self.utterance.is_none());
            assert!(!self.session.busy && !self.conversation.session.busy);
            assert_eq!(self.last_reply.as_deref(), Some("没有待重新规划的应用启动请求。"));
        }
        // Real physical input takes priority while an agent owns the desktop.
        for kind in ["鼠标移动", "滚轮", "键盘"] {
            self.begin_job();
            let job = self.job.as_mut().unwrap();
            job.agent = true;
            job.desktop_active.store(true, Ordering::Release);
            let token = job.cancel.clone();
            let begin = Instant::now();
            if kind == "鼠标移动" {
                self.moving(8., 0.);
            } else {
                self.passive_input(kind);
            }
            assert!(self.job.is_none() && token.check().is_err());
            println!(
                "manual takeover {kind}: callback to closed task {} us",
                begin.elapsed().as_micros()
            );
        }
        self.begin_job();
        let token = self.job.as_ref().unwrap().cancel.clone();
        let old = token.scoped();
        let stale_lease = old.begin_action().unwrap();
        assert!(token.revise());
        let (reply, response) = mpsc::channel();
        self.tx
            .send(Event::Switch(
                self.session.revision,
                old.clone(),
                "不存在的测试应用".into(),
                true,
                None,
                stale_lease,
                reply,
            ))
            .unwrap();
        let (reply, capture) = mpsc::channel();
        self.tx
            .send(Event::AgentCapture(self.session.revision, old, reply))
            .unwrap();
        self.tick();
        assert!(response.try_recv().unwrap().unwrap_err().contains("意图已更新"));
        assert!(capture.try_recv().unwrap().unwrap_err().contains("意图已更新"));
        assert!(self.switching.is_none() && self.agent_capture.is_none());
        self.stop();
        println!(
            "voice continuation verified: ambient speech ignored, direct commands delivered without wake word, explicit stop cancels, completed tasks accept direct follow-ups"
        );
    }
    pub(in crate::native) unsafe fn check_task_presentation(&mut self) {
        self.headless = true;
        self.settings.speak_enabled = false;
        self.clear_log();
        self.switch_surface(Surface::Mini);
        self.add("你", "打开计算器");
        self.begin_job();
        self.job.as_mut().unwrap().plan = Some(Plan::local("打开计算器").unwrap());
        // Test the presenter with a fixture receipt; no app is launched.
        self.complete(Ok("已核实计算器在前台".into()));
        assert!(self.compact);
        self.toggle_compact();
        assert!(!self.compact);
        self.transcript.borrow().check_answer_visible("已核实计算器在前台");
        self.begin_job();
        self.toggle_compact();
        assert!(self.compact && self.job.is_some());
        self.toggle_compact();
        assert!(!self.compact && self.job.is_some());
        self.cancel_request();
        self.check_positions();
        println!("task result remains visible; compact execution and manual expand/collapse verified");
    }
}
