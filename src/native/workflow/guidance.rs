// [INPUT]: 指引命令和屏幕目标。
// [OUTPUT]: 切换指引模式并验证标注行为。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// ---- Interaction guidance and control check --------------------------------
// Drives the real App command routing against a real AppKit fixture window:
// guidance-only marks the target via OCR without any click, clearing hides the
// overlay, switching to acting clicks the last target, action speed changes
// the measured pause, model speed changes the measured streaming tick, and
// stopping reading / stopping the task / restarting keep or reset the right
// state. Annotations on/off is observed on the real overlay window.

impl App {
    pub(in crate::native) unsafe fn route_guidance(
        &mut self,
        effect: crate::conversation::guidance::Effect,
        trimmed: &str,
        from_queue: bool,
    ) {
        use crate::conversation::guidance::Effect;
        match effect {
            Effect::Ignored => {}
            Effect::Annotate { target, shown } => {
                if !from_queue {
                    self.add("你", trimmed);
                }
                if !shown {
                    let _: () = msg_send![self.overlay, orderOut: NIL];
                    set(self.status, &format!("只指引：定位「{target}」（屏幕标注已关闭）"));
                    return;
                }
                match self.guidance_annotate(&target) {
                    Ok(()) => set(self.status, &format!("只指引：圈出「{target}」，不点击")),
                    Err(error) => {
                        let _: () = msg_send![self.overlay, orderOut: NIL];
                        set(self.status, &format!("只指引：未找到「{target}」（{error}），不点击"));
                    }
                }
            }
            Effect::ClearAnnotation => {
                if !from_queue {
                    self.add("你", trimmed);
                }
                self.clear_target();
                set(self.status, "已清除标注");
            }
            Effect::Act { target: Some(target) } => {
                if !from_queue {
                    self.add("你", trimmed);
                }
                if !self.demo.active {
                    let request = format!(
                        "{trimmed}\n用户刚才指引的目标：{target}。请重新观察当前窗口后决定工具，旧标注不代表当前定位。"
                    );
                    if self.job.is_some() {
                        self.route_during_task(request);
                    } else {
                        self.route_new_request(&request);
                    }
                    return;
                }
                self.clear_target();
                set(self.status, &format!("替你操作：定位并点击「{target}」"));
                match self.guidance_click_target(&target) {
                    Ok(()) => set(self.status, &format!("已替你操作：「{target}」")),
                    Err(error) => {
                        set(self.status, &format!("未能直接定位「{target}」：{error}"));
                        self.dispatch(&format!("替我操作：{target}"), false);
                    }
                }
            }
            Effect::Act { target: None } => {
                if !from_queue {
                    self.add("你", trimmed);
                }
                set(self.status, "已切换为替你操作，请指定目标");
            }
            Effect::Continue { resumed } => {
                if resumed {
                    if !from_queue {
                        self.add("你", trimmed);
                    }
                    self.resume();
                } else {
                    set(self.status, "没有需要继续的任务");
                }
            }
            Effect::StopReading => {
                if !from_queue {
                    self.add("你", trimmed);
                }
                self.cancel_conversation();
                self.interrupt_playback();
                set(self.status, "已停止朗读 · 任务状态保持");
            }
            Effect::StopTask => {
                if !from_queue {
                    self.add("你", trimmed);
                }
                self.stop_task();
            }
            Effect::Restart => {
                if !from_queue {
                    self.add("你", trimmed);
                }
                self.stop();
                self.clear_target();
                self.conversation.session.reset();
                set(self.status, "已重新开始");
            }
            Effect::ControlsChanged(message) => {
                if !from_queue {
                    self.add("你", trimmed);
                }
                set(self.status, &message);
            }
        }
    }

    unsafe fn guidance_annotate(&mut self, target: &str) -> Result<(), String> {
        let _: () = msg_send![self.overlay, orderOut: NIL];
        std::thread::sleep(std::time::Duration::from_millis(45));
        let (frame, _) = guidance_locate(target)?;
        self.mark(rect(
            frame.x - 3.,
            screen_height() - frame.y - frame.height - 3.,
            frame.width + 6.,
            frame.height + 6.,
        ));
        Ok(())
    }

    unsafe fn guidance_click_target(&mut self, target: &str) -> Result<(), String> {
        let _: () = msg_send![self.overlay, orderOut: NIL];
        std::thread::sleep(std::time::Duration::from_millis(45));
        let (frame, _) = guidance_locate(target)?;
        let pause = crate::conversation::guidance::action_pause_ms();
        if pause > 0 {
            std::thread::sleep(std::time::Duration::from_millis(pause));
        }
        vision_click(frame.center())
    }
}

// Locate a visible text target on the frontmost window through a fresh
// screenshot and local OCR. Used only to mark or click after an explicit
// guidance/acting command; never invoked by ordinary desktop tasks.
unsafe fn guidance_locate(
    target: &str,
) -> Result<
    (
        crate::desktop::vision_targets::Rect,
        crate::desktop::vision_targets::Rect,
    ),
    String,
> {
    use crate::desktop::vision_targets::{Rect, Tracker};
    let pid = active();
    let screens = vision_screens();
    let (window_frame, display) = if let Some(window) = controls::pilot::tracking_window(pid) {
        let f = window.frame;
        let rect = Rect::new(f.origin.x, f.origin.y, f.size.width, f.size.height);
        let display = screens.display_for(&rect).map(|d| d.id).unwrap_or(1);
        (rect, display)
    } else {
        let screen = screen_frame();
        let height = screen.size.height;
        let rect = Rect::new(
            screen.origin.x,
            height - (screen.origin.y + screen.size.height),
            screen.size.width,
            screen.size.height,
        );
        let display = screens.display_for(&rect).map(|d| d.id).unwrap_or(1);
        (rect, display)
    };
    let regions = vision_capture("guidance", display)?;
    let title = "guidance";
    let mut tracker = Tracker::new(title);
    let target_frame = tracker
        .locate(target, &screens, display, title, window_frame, &regions)
        .map_err(|relocation| relocation.label())?
        .frame;
    Ok((target_frame, window_frame))
}

pub(in crate::native) unsafe fn check_guidance(a: &mut App, fixture_app: &str) {
    use crate::conversation::guidance::{self, Mode, Speed};
    let fixture_dir = std::path::Path::new(fixture_app);
    let binary = fixture_dir.join("Contents/MacOS/WaliVisionFixture");
    let binary = if binary.exists() {
        binary
    } else {
        fixture_dir.to_path_buf()
    };
    if !binary.exists() {
        eprintln!("找不到视觉夹具：{}", binary.display());
        std::process::exit(1);
    }
    if let Some(state) = vision_state()
        && let Some(pid) = state.get("pid").and_then(|v| v.parse::<i32>().ok())
    {
        let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
    }
    let _ = std::fs::remove_file(VISION_CONTROL);
    let _ = std::fs::remove_file(VISION_STATE);
    let child = std::process::Command::new(&binary)
        .arg("canvas")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动视觉夹具：{e}"))
        .unwrap();
    let finish = |pid: i32| {
        let mut seq = 0u64;
        let _ = vision_command(&mut seq, "quit");
        std::thread::sleep(std::time::Duration::from_millis(150));
        let _ = std::process::Command::new("/bin/kill").arg(pid.to_string()).status();
        let _ = std::fs::remove_file(VISION_CONTROL);
        let _ = std::fs::remove_file(VISION_STATE);
    };
    let result: Result<(), String> = (|| {
        vision_wait("视觉夹具就绪", 15000, |s| {
            s.get("ready").map(String::as_str) == Some("1") && s.get("mode").map(String::as_str) == Some("canvas")
        })?;
        std::thread::sleep(std::time::Duration::from_millis(350));
        // Keep WaLi's own window out of the screenshot; only the overlay is
        // shown for annotation checks.
        let _: () = msg_send![a.w, orderOut: NIL];
        a.settings.speak_enabled = false;
        a.guidance = crate::conversation::guidance::Session::new(crate::conversation::guidance::Controls::default());
        guidance::set_action_pause(guidance::Speed::Normal.action_pause_ms());

        let hits = |s: &std::collections::BTreeMap<String, String>| {
            s.get("hits").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0)
        };
        let misses = |s: &std::collections::BTreeMap<String, String>| {
            s.get("misses").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0)
        };
        let overlay_visible = |app: &App| -> bool {
            let visible: Bool = msg_send![app.overlay, isVisible];
            visible.as_bool()
        };
        let overlay_top_left = |app: &App| -> crate::desktop::vision_targets::Rect {
            let frame: NSRect = msg_send![app.overlay, frame];
            let height = screen_frame().size.height;
            crate::desktop::vision_targets::Rect::new(
                frame.origin.x,
                height - (frame.origin.y + frame.size.height),
                frame.size.width,
                frame.size.height,
            )
        };

        // 1. Guidance only: annotation appears at the OCR-located target, no
        //    click and no task are produced.
        a.route_input("请帮我圈出 画布目标".into(), false);
        if a.guidance.mode != Mode::Guide
            || a.guidance.annotation.as_deref() != Some("画布目标")
            || a.job.is_some()
            || a.session.busy
        {
            return Err(format!(
                "只指引不应创建任务或切换模式：mode={:?} annotation={:?} job={} busy={}",
                a.guidance.mode,
                a.guidance.annotation,
                a.job.is_some(),
                a.session.busy
            ));
        }
        if !overlay_visible(a) {
            return Err("指引标注未显示屏幕 overlay".into());
        }
        let overlay = overlay_top_left(a);
        let checked = vision_wait("指引只标注不点击", 800, |s| hits(s) == 0 && misses(s) == 0)?;
        let target = crate::desktop::vision_targets::Rect::new(
            vision_number(&checked, "target_x"),
            vision_number(&checked, "target_y"),
            vision_number(&checked, "target_w"),
            vision_number(&checked, "target_h"),
        );
        if !overlay.overlaps(&target) {
            return Err(format!(
                "标注位置未覆盖目标：overlay=({:.0},{:.0},{:.0},{:.0}) target=({:.0},{:.0},{:.0},{:.0})",
                overlay.x, overlay.y, overlay.width, overlay.height, target.x, target.y, target.width, target.height
            ));
        }
        println!(
            "交互控制: 只指给我看「画布目标」→ 屏幕标注显示于目标（{:.0},{:.0} {:.0}×{:.0}），夹具命中 {}，未创建任务",
            overlay.x,
            overlay.y,
            overlay.width,
            overlay.height,
            hits(&checked)
        );

        // 2. Clearing the annotation hides the overlay and still never clicks.
        a.route_input("清除标注".into(), false);
        std::thread::sleep(std::time::Duration::from_millis(120));
        if a.guidance.annotation.is_some() || overlay_visible(a) {
            return Err("清除标注后 overlay 仍可见或标注仍在记录中".into());
        }
        let cleared = vision_state().ok_or("夹具状态丢失")?;
        if hits(&cleared) != 0 || misses(&cleared) != 0 {
            return Err("清除标注过程产生了点击".into());
        }
        println!("交互控制: 清除标注 → overlay 隐藏，夹具命中保持 0");

        // 3. Per-action speed is measured around a real click on the fixture.
        a.route_input("操作速度慢一点".into(), false);
        if a.guidance.controls.action_speed != Speed::Slow
            || guidance::action_pause_ms() != Speed::Slow.action_pause_ms()
            || a.guidance.controls.model_speed != Speed::Normal
            || !a.guidance.controls.annotations
        {
            return Err("操作速度控制影响了其它控制项".into());
        }
        a.route_input("指给我看 画布目标".into(), false);
        if a.guidance.annotation.as_deref() != Some("画布目标") || !overlay_visible(a) {
            return Err("指给我看未显示标注".into());
        }
        let slow_start = Instant::now();
        a.route_input("替我操作".into(), false);
        if a.guidance.mode != Mode::Act {
            return Err("替我操作未切换为执行模式".into());
        }
        let slow_state = vision_wait("慢速执行命中", 4000, |s| hits(s) == 1)?;
        let slow_ms = slow_start.elapsed().as_millis() as u64;
        if misses(&slow_state) != 0 || overlay_visible(a) {
            return Err("接续执行点击偏离目标或标注未收起".into());
        }
        println!(
            "交互控制: 替我操作接续最近目标「画布目标」→ 命中 {}，操作速度慢耗时 {}ms",
            hits(&slow_state),
            slow_ms
        );

        // 4. Fast action speed: same click, materially shorter measured wait.
        a.route_input("操作速度快一点".into(), false);
        if a.guidance.controls.action_speed != Speed::Fast
            || guidance::action_pause_ms() != 0
            || a.guidance.controls.model_speed != Speed::Normal
        {
            return Err("快速操作未生效或影响模型速度".into());
        }
        a.route_input("圈出 画布目标".into(), false);
        let fast_start = Instant::now();
        a.route_input("替我操作".into(), false);
        let fast_state = vision_wait("快速执行命中", 4000, |s| hits(s) == 2)?;
        let fast_ms = fast_start.elapsed().as_millis() as u64;
        if misses(&fast_state) != 0 {
            return Err("快速操作点击偏离目标".into());
        }
        if slow_ms <= fast_ms + 150 {
            return Err(format!("操作速度未产生可测差异：慢 {}ms vs 快 {}ms", slow_ms, fast_ms));
        }
        println!(
            "交互控制: 操作速度快 → 命中 {}，耗时 {}ms（慢 {}ms vs 快 {}ms，差值 {}ms）",
            hits(&fast_state),
            fast_ms,
            slow_ms,
            fast_ms,
            slow_ms.saturating_sub(fast_ms)
        );

        // 5. Model streaming speed is independent and measured on real event
        //    ticks; action speed stays fast.
        a.route_input("模型速度慢一点".into(), false);
        if a.guidance.controls.model_speed != Speed::Slow
            || a.guidance.controls.action_speed != Speed::Fast
            || guidance::action_pause_ms() != 0
            || !a.guidance.controls.annotations
        {
            return Err("模型速度控制影响了操作速度或标注".into());
        }
        let (slow_id, _) = a.session.begin("模型速度核验".into());
        for _ in 0..3 {
            a.tx.send(Event::Delta(slow_id, "慢".into())).unwrap();
        }
        let tick_start = Instant::now();
        a.tick();
        let slow_tick = tick_start.elapsed().as_millis() as u64;
        a.tx.send(Event::Reply(slow_id, Ok("慢".into()))).unwrap();
        a.tick();
        a.route_input("模型速度快一点".into(), false);
        if a.guidance.controls.model_speed != Speed::Fast || a.guidance.controls.action_speed != Speed::Fast {
            return Err("快速模型回复未保持操作速度独立".into());
        }
        let (fast_id, _) = a.session.begin("模型速度核验".into());
        for _ in 0..3 {
            a.tx.send(Event::Delta(fast_id, "快".into())).unwrap();
        }
        let tick_start = Instant::now();
        a.tick();
        let fast_tick = tick_start.elapsed().as_millis() as u64;
        a.tx.send(Event::Reply(fast_id, Ok("快".into()))).unwrap();
        a.tick();
        if slow_tick < 180 || slow_tick <= fast_tick + 120 {
            return Err(format!(
                "模型速度未产生可测差异：慢 {}ms vs 快 {}ms",
                slow_tick, fast_tick
            ));
        }
        println!(
            "交互控制: 模型速度独立控制 → 3 段流式慢 {}ms vs 快 {}ms，操作速度保持 0ms",
            slow_tick, fast_tick
        );

        // 6. Annotations off hides marking without changing either speed.
        a.route_input("关闭屏幕标注".into(), false);
        if a.guidance.controls.annotations
            || a.guidance.controls.action_speed != Speed::Fast
            || a.guidance.controls.model_speed != Speed::Fast
        {
            return Err("关闭标注影响了速度控制项".into());
        }
        a.route_input("圈出 画布目标".into(), false);
        std::thread::sleep(std::time::Duration::from_millis(150));
        if a.guidance.annotation.is_some() || overlay_visible(a) {
            return Err("关闭标注后仍显示 overlay 或记录标注".into());
        }
        let hidden = vision_state().ok_or("夹具状态丢失")?;
        if hits(&hidden) != 2 {
            return Err("关闭标注后的指引产生了点击".into());
        }
        a.route_input("打开屏幕标注".into(), false);
        a.route_input("圈出 画布目标".into(), false);
        if !a.guidance.controls.annotations
            || a.guidance.annotation.as_deref() != Some("画布目标")
            || !overlay_visible(a)
        {
            return Err("重新打开标注后 overlay 未显示".into());
        }
        println!("交互控制: 屏幕标注独立开关 → 关闭时仅提示不显示，重新打开后恢复显示");

        // 7. Interrupting speech keeps the task and its queue.
        a.begin_job();
        if let Some(job) = a.job.as_mut() {
            job.goal = Some("打断朗读核验".into());
        }
        a.session.enqueue("后面一项".into(), "后面一项".into());
        a.feed_reply("正在朗读的一段内容。", false);
        if a.playback.has_pending() && a.duplex.active_reply().is_none() {
            return Err("朗读模拟未建立活动回复".into());
        }
        let before_reading = a.guidance.generation;
        a.route_input("别读了".into(), false);
        if a.job.is_none()
            || !a.guidance.task_active
            || a.guidance.reading
            || a.guidance.queue != 1
            || a.session.queued() != 1
            || a.guidance.generation != before_reading
            || a.playback.has_pending()
            || a.duplex.active_reply().is_some()
        {
            return Err(format!(
                "打断朗读应仅停止朗读并保留任务：job={} active={} reading={} queue={} session_q={} gen={}/{} playback={} reply={}",
                a.job.is_some(),
                a.guidance.task_active,
                a.guidance.reading,
                a.guidance.queue,
                a.session.queued(),
                a.guidance.generation,
                before_reading,
                a.playback.has_pending(),
                a.duplex.active_reply().is_some()
            ));
        }
        println!("交互控制: 别读了 → 朗读打断，任务与队列 1 项保持，代次不变");

        // 8. Stopping the task clears the job and queue and advances the
        //    generation.
        let before_stop = a.guidance.generation;
        a.route_input("停止任务".into(), false);
        if a.job.is_some()
            || a.guidance.task_active
            || a.guidance.queue != 0
            || a.session.queued() != 0
            || a.guidance.reading
            || a.guidance.generation != before_stop + 1
            || overlay_visible(a)
        {
            return Err(format!(
                "停止任务后状态未清空：job={} active={} queue={} session_q={} gen={}/{} overlay={}",
                a.job.is_some(),
                a.guidance.task_active,
                a.guidance.queue,
                a.session.queued(),
                a.guidance.generation,
                before_stop + 1,
                overlay_visible(a)
            ));
        }
        println!(
            "交互控制: 停止任务 → 任务与队列清空，工作代次 {} → {}",
            before_stop,
            before_stop + 1
        );

        // 8b. Any new typed input interrupts reading immediately, including a
        //     plain acknowledgement or a local command that never opens a
        //     model request.
        for (input, expect) in [("好的", "好的。"), ("查看数据流", "数据流与留存清单")] {
            a.feed_reply("正在朗读的旧回复内容。", true);
            a.resume_voice = Some(Instant::now());
            if !a.playback.has_pending() || a.duplex.active_reply().is_none() {
                return Err("朗读模拟未建立活动回复".into());
            }
            a.last_reply = None;
            a.route_input(input.into(), false);
            let reply = a.last_reply.clone().unwrap_or_default();
            if a.resume_voice.is_some()
                || a.playback.has_pending()
                || a.duplex.active_reply().is_some()
                || !reply.contains(expect)
                || text(a.status) != "已回答 · 可以继续追问"
            {
                return Err(format!(
                    "朗读中输入「{input}」应直接打断并处理：reading={} playback={} active={} status={} reply={}",
                    a.resume_voice.is_some(),
                    a.playback.has_pending(),
                    a.duplex.active_reply().is_some(),
                    text(a.status),
                    reply
                ));
            }
        }
        println!("交互控制: 朗读中输入新内容 → 立即打断并处理新输入（普通回复与本地数据流指令）");

        // 8c. While the chat waits for the wake word (right after a desktop
        //     task completes), local ASR commonly writes 瓦力 as a homophone.
        //     Those spellings must still be heard as the wake word and stop
        //     the current reading.
        for wake in ["瓦丽", "wa利", "黑瓦力", "瓦砾"] {
            a.feed_reply("正在朗读的旧回复内容。", true);
            a.resume_voice = Some(Instant::now());
            a.mic_on = true;
            a.attention.reset();
            if !a.playback.has_pending() || a.duplex.active_reply().is_none() {
                return Err("朗读模拟未建立活动回复".into());
            }
            a.tx.send(Event::Speech(a.mic, vec![wake.into()], false)).unwrap();
            a.tick();
            let status = text(a.status);
            a.mic_on = false;
            a.attention.reset();
            if a.resume_voice.is_some()
                || a.playback.has_pending()
                || a.duplex.active_reply().is_some()
                || status != "正在听 · 可以继续说"
            {
                return Err(format!(
                    "等待唤醒时识别为「{wake}」应立刻打断朗读：reading={} playback={} active={} status={}",
                    a.resume_voice.is_some(),
                    a.playback.has_pending(),
                    a.duplex.active_reply().is_some(),
                    status
                ));
            }
        }
        println!("交互控制: 等待「瓦力」时识别为 瓦丽/wa利/黑瓦力/瓦砾 → 同音称谓同样立即打断朗读");

        // 9. Restart resets targeting and mode; no extra click occurs.
        a.route_input("指给我看 画布目标".into(), false);
        a.route_input("替我操作，画布目标".into(), false);
        vision_wait("重新开始前点击命中", 4000, |s| hits(s) == 3)?;
        a.begin_job();
        a.session.enqueue("待清理".into(), "待清理".into());
        let before_restart = a.guidance.generation;
        a.route_input("重新开始".into(), false);
        let restarted = vision_wait("重新开始后无点击", 500, |s| hits(s) == 3)?;
        if a.job.is_some()
            || a.session.queued() != 0
            || a.guidance.mode != Mode::Guide
            || a.guidance.last_target.is_some()
            || a.guidance.annotation.is_some()
            || a.guidance.generation != before_restart + 1
            || overlay_visible(a)
            || misses(&restarted) != 0
        {
            return Err(format!(
                "重新开始后未完全重置：job={} queue={} mode={:?} last={:?} annotation={:?} gen={}/{} overlay={} misses={}",
                a.job.is_some(),
                a.session.queued(),
                a.guidance.mode,
                a.guidance.last_target,
                a.guidance.annotation,
                a.guidance.generation,
                before_restart + 1,
                overlay_visible(a),
                misses(&restarted)
            ));
        }
        println!(
            "交互控制: 重新开始 → 模式回到指引，最近目标/标注/队列清空，代次 {} → {}，夹具命中保持 {}",
            before_restart,
            before_restart + 1,
            hits(&restarted)
        );

        println!(
            "交互控制与引导验证通过：只指引 0 点击、清除标注隐藏、接续执行命中 3 次、打断朗读保留任务、朗读中输入新内容即刻打断、等待唤醒时同音称谓也打断朗读、停止任务清空队列、重新开始重置；操作速度/模型速度/屏幕标注独立受控"
        );
        Ok(())
    })();
    let state_pid = vision_state()
        .and_then(|s| s.get("pid").and_then(|v| v.parse::<i32>().ok()))
        .unwrap_or(child.id() as i32);
    finish(state_pid);
    guidance::set_action_pause(Speed::Normal.action_pause_ms());
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
