// [INPUT]: 合成听写事件与任务状态。
// [OUTPUT]: 验证语音接续和任务展示。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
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
        // ignored, the final goes straight to the running task.
        self.tx
            .send(Event::Speech(self.mic, vec!["整理成".into()], false))
            .unwrap();
        self.tick();
        assert!(self.job.is_some() && self.utterance.is_none());
        assert!(rx.try_recv().is_err());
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
        self.submit("然后打开计算器".into());
        assert!(self.job.is_some() && self.session.queued() == 1);
        self.tx
            .send(Event::Speech(self.mic, vec!["停止任务".into()], true))
            .unwrap();
        self.tick();
        assert!(self.job.is_none() && token.check().is_err());
        assert_eq!(self.session.queued(), 0);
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
        println!("task result remains visible; compact execution and manual expand/collapse verified");
    }
}
