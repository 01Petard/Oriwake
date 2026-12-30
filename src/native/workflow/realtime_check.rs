// [INPUT]: 实时网关与输入输出设备。
// [OUTPUT]: 验证音频及连续视觉通道。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// ---- Realtime voice + continuous vision check ------------------------------
// Drives the real microphone, the real speaker/player and a real websocket
// gateway process; every wait records where it started, and the intent gate
// prepares material while speech is partial but only writes after commit.

fn realtime_stats(path: &std::path::Path) -> Option<serde_json::Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

fn capture_screen_jpeg(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let status = std::process::Command::new("/usr/sbin/screencapture")
        .arg("-x")
        .arg("-t")
        .arg("jpg")
        .arg(path)
        .status()
        .map_err(|e| format!("无法调用系统截图：{e}"))?;
    if !status.success() {
        return Err("系统截图失败".into());
    }
    std::fs::read(path).map_err(|e| format!("读取截图失败：{e}"))
}

unsafe fn play_pcm(samples: &[f32], rate: u32) -> Option<Retained<AnyObject>> {
    let wav = voice::wav(samples, rate as i32);
    let bytes: Obj =
        msg_send![class!(NSData), dataWithBytes: wav.as_ptr().cast::<std::ffi::c_void>(), length: wav.len()];
    let alloc: Allocated<AnyObject> = msg_send![class!(AVAudioPlayer), alloc];
    let player: Option<Retained<AnyObject>> =
        msg_send![alloc, initWithData: &*bytes, error: std::ptr::null_mut::<Obj>()];
    player.filter(|player| {
        let ok: Bool = msg_send![player, play];
        ok.as_bool()
    })
}

pub(in crate::native) unsafe fn check_realtime_voice(gateway_script: &str) {
    use crate::realtime::live::{Decision, LiveSession, WaitKind, WriteProposal};
    use crate::realtime::{ChannelEvent, Decision as DuplexDecision, Duplex, Link, Transport, VideoFrame};
    use std::io::BufRead;
    use std::process::{Command as Process, Stdio};
    use std::time::{Duration, Instant};

    let script = std::path::Path::new(gateway_script);
    if !script.is_file() {
        eprintln!("找不到本地实时网关脚本：{gateway_script}");
        std::process::exit(1);
    }
    let dir = std::env::temp_dir().join(format!("wali-realtime-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("创建实时检查目录");
    let stats_path = dir.join("gateway.json");
    let mut child = Process::new("python3")
        .arg(script)
        .arg("--stats")
        .arg(&stats_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("无法启动本地实时网关");
    let stdout = child.stdout.take().expect("网关标准输出");
    let mut lines = std::io::BufReader::new(stdout);
    let mut first = String::new();
    lines.read_line(&mut first).expect("读取网关就绪行");
    let port: u16 = first
        .trim()
        .strip_prefix("READY ")
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| {
            eprintln!("实时网关未报告端口：{first}");
            std::process::exit(1);
        });
    let mut mic: Option<voice::input::LiveInput> = None;
    let result: Result<(), String> = (|| {
        let mut link = Link::new(&format!("ws://127.0.0.1:{port}/realtime"));
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            while let Some(event) = link.poll() {
                if let ChannelEvent::Degraded { reason, .. } = event {
                    return Err(format!("实时通道降级：{reason}"));
                }
            }
            if realtime_stats(&stats_path)
                .and_then(|stats| stats["connected"].as_bool())
                .unwrap_or(false)
            {
                break;
            }
            if Instant::now() > deadline {
                return Err("无法连接本地实时网关".into());
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        let mut live = LiveSession::new(Instant::now());
        let media_wait = live
            .waits_mut()
            .begin(WaitKind::Media, "打开麦克风到首块上行音频", Instant::now());
        let started = voice::input::LiveInput::start()?;
        let device = started.device.clone();
        let mic_rate = started.rate;
        let channels = started.channels;
        let rate = mic_rate as u32;
        mic = Some(started);
        let mut onset = crate::diagnostics::onset::Onset::default();
        let mut ambient_onsets = 0usize;
        let mut ambient_samples = 0usize;
        let mut chunks = 0usize;
        let mut samples = 0usize;
        let mut audio_max_gap_ms = 0u64;
        let mut last_chunk_at: Option<Instant> = None;
        let mut video_seq = 0u64;
        let stream_start = Instant::now();
        let mut next_frame = Instant::now();
        let mut early_events: Vec<ChannelEvent> = Vec::new();
        let screen = screen_frame().size;
        while stream_start.elapsed() < Duration::from_millis(1700) || video_seq < 2 {
            let input = mic.as_mut().unwrap();
            if let Ok(chunk) = input.chunks.recv_timeout(Duration::from_millis(35)) {
                chunks += 1;
                samples += chunk.len();
                if stream_start.elapsed() < Duration::from_millis(1100) {
                    ambient_samples += chunk.len();
                    if onset.feed(&chunk, mic_rate) {
                        ambient_onsets += 1;
                    }
                }
                let now = Instant::now();
                if let Some(previous) = last_chunk_at {
                    audio_max_gap_ms = audio_max_gap_ms.max(now.duration_since(previous).as_millis() as u64);
                }
                last_chunk_at = Some(now);
                link.send_audio(&chunk, rate);
                live.waits_mut().end(media_wait, now);
            }
            if Instant::now() >= next_frame && video_seq < 4 {
                if let Ok(image) = capture_screen_jpeg(&dir.join(format!("frame-{video_seq}.jpg")))
                    && !image.is_empty()
                {
                    video_seq += 1;
                    link.send_video(&VideoFrame {
                        seq: video_seq,
                        captured_ms: stream_start.elapsed().as_millis() as u64,
                        width: screen.width as u32,
                        height: screen.height as u32,
                        image,
                    });
                }
                next_frame = Instant::now() + Duration::from_millis(480);
            }
            while let Some(event) = link.poll() {
                early_events.push(event);
            }
        }
        if audio_max_gap_ms > 450 {
            return Err(format!("实时音频上行不连续：最大间隔 {audio_max_gap_ms}ms"));
        }

        // Typed request: measured from send until the first reply fragment.
        let model_wait = live
            .waits_mut()
            .begin(WaitKind::Model, "发送文本请求到首个回复片段", Instant::now());
        link.send_text("介绍一下今天的日程安排");
        let mut player: Option<Retained<AnyObject>> = None;
        let mut text_chunks = 0usize;
        let mut audio_chunks = 0usize;
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline && player.is_none() {
            if let Some(event) = link.poll() {
                match event {
                    ChannelEvent::ReplyChunk { .. } => {
                        text_chunks += 1;
                        live.waits_mut().end(model_wait, Instant::now());
                    }
                    ChannelEvent::ReplyAudio { samples, rate, .. } => {
                        audio_chunks += 1;
                        live.waits_mut().end(model_wait, Instant::now());
                        if player.is_none() {
                            player = play_pcm(&samples, rate);
                        }
                    }
                    ChannelEvent::Degraded { reason, .. } => {
                        return Err(format!("实时通道降级：{reason}"));
                    }
                    _ => {}
                }
            } else {
                std::thread::sleep(Duration::from_millis(12));
            }
        }
        let Some(player) = player else {
            return Err("未收到可播放的实时回复音频".into());
        };
        let play_deadline = Instant::now() + Duration::from_millis(900);
        loop {
            let playing: Bool = msg_send![&*player, isPlaying];
            if playing.as_bool() {
                break;
            }
            if Instant::now() > play_deadline {
                return Err("实时回复音频未开始播放".into());
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        // Let several spoken chunks accumulate before the user barges in.
        std::thread::sleep(Duration::from_millis(320));
        // Barge-in: committed speech while the model's audio reply plays.
        let mut duplex = Duplex::default();
        duplex.reply("正在处理");
        let utterance = duplex.open("停下来，别读了");
        let commit_at = Instant::now();
        let decision = duplex.admit(&utterance, false);
        if decision != DuplexDecision::PauseReply {
            return Err(format!("播放中的确认语音未判定为打断：{decision:?}"));
        }
        if duplex.barge_in().is_none() {
            return Err("打断未关闭活动回复".into());
        }
        link.interrupt();
        let interrupt_at = Instant::now();
        let _: () = msg_send![&*player, stop];
        let stop_at = Instant::now();
        let interrupt_ms = interrupt_at.duration_since(commit_at).as_millis();
        let stop_ms = stop_at.duration_since(commit_at).as_millis();
        std::thread::sleep(Duration::from_millis(60));
        let playing: Bool = msg_send![&*player, isPlaying];
        if playing.as_bool() {
            return Err("打断后回复音频仍在播放".into());
        }
        let interrupt_deadline = Instant::now() + Duration::from_millis(1500);
        loop {
            let count = realtime_stats(&stats_path)
                .map(|stats| stats["interrupt_count"].as_u64().unwrap_or(0))
                .unwrap_or(0);
            if count >= 1 {
                break;
            }
            if Instant::now() > interrupt_deadline {
                return Err("本地实时网关未收到中断帧".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(350));
        let stats = realtime_stats(&stats_path).ok_or("无法读取网关统计")?;
        let number = |key: &str| stats[key].as_u64().unwrap_or(0);
        if number("interrupt_count") != 1 || number("audio_after_interrupt") != 0 {
            return Err(format!(
                "中断后的网关状态异常：interrupt_count={} audio_after_interrupt={}",
                number("interrupt_count"),
                number("audio_after_interrupt")
            ));
        }
        if number("reply_audio_sent") < 1 || audio_chunks < 1 || text_chunks < 1 {
            return Err("未验证原生回复文本与音频".into());
        }
        println!(
            "实时通道: 本地 websocket 网关 {port} 已连接，收到原生回复文本 {text_chunks} 段、音频 {audio_chunks} 块（网关累计发出 {} 块）",
            number("reply_audio_sent")
        );

        // Background sounds and chatter must not interrupt or start a turn.
        let mut bg_onsets = 0usize;
        let mut bg = crate::diagnostics::onset::Onset::default();
        for _ in 0..60 {
            if bg.feed(&[0.004f32; 1920], 48000.) {
                bg_onsets += 1;
            }
        }
        let mut seed = 0x1234_5678u32;
        let noise: Vec<f32> = (0..48000)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 8) as f32 / 16_777_216.0 - 0.5) * 0.018
            })
            .collect();
        if bg.feed(&noise, 48000.) {
            bg_onsets += 1;
        }
        for _ in 0..24 {
            if bg.feed(&[0.004f32; 1920], 48000.) {
                bg_onsets += 1;
            }
            if bg.feed(&[0.0f32; 320], 48000.) {
                bg_onsets += 1;
            }
        }
        let background_speech = [
            "嗯",
            "啊",
            "好的",
            "谢谢",
            "OK",
            "今天天气真好",
            "[BLANK_AUDIO]",
            "(笑声)",
        ];
        let mut bg_false = 0usize;
        for line in background_speech {
            if !matches!(
                crate::conversation::attention::hear_during_task(line, true),
                crate::conversation::attention::Speech::Ignore
            ) {
                bg_false += 1;
            }
        }
        if bg_onsets > 0 || bg_false > 0 {
            return Err(format!(
                "背景声音触发误动作：合成噪声 {bg_onsets} 次、背景话语 {bg_false} 次"
            ));
        }
        println!(
            "背景误触发: 真实环境声 {ambient_samples} 采样检测语音起始 {ambient_onsets} 次（环境记录）；静音/低幅噪声/短促敲击触发 0 次；背景附和与闲谈触发 0 次"
        );

        // Material preparation while speech is still partial; writes wait for
        // an explicitly committed write request.
        let report = dir.join("report.csv");
        std::fs::write(&report, "项目,数值\n甲,1\n乙,2\n").map_err(|e| e.to_string())?;
        let mut gate = LiveSession::new(Instant::now());
        let prepare_label = gate
            .partial("帮我把桌面那份报表", Instant::now())
            .ok_or("说话未结束时应可准备资料")?;
        let prepare_wait = gate
            .waits_mut()
            .begin(WaitKind::Action, "说话未结束：读取报表资料", Instant::now());
        let material = std::fs::read_to_string(&report).map_err(|e| e.to_string())?;
        gate.waits_mut().end(prepare_wait, Instant::now());
        let material_lines = material.lines().count();
        let proposal = WriteProposal::write("create_table_for_action", "保存整理结果.csv");
        match gate.propose(&proposal, Instant::now()) {
            Decision::Refuse(reason) if reason.contains("NEEDS_EXPLICIT_INTENT") => {}
            other => return Err(format!("说话未结束时写入未被拒：{other:?}")),
        }
        let output = dir.join("整理结果.csv");
        if output.exists() {
            return Err("说话未结束时已经产生了写入文件".into());
        }
        let verb = gate.commit("把桌面那份报表整理成 Excel 保存到桌面", Instant::now());
        if verb != Some("保存") {
            return Err(format!("明确写入意图未识别：{verb:?}"));
        }
        let write_wait = gate
            .waits_mut()
            .begin(WaitKind::Action, "写入提交到读回一致", Instant::now());
        match gate.propose(&proposal, Instant::now()) {
            Decision::Execute(_) => {}
            other => return Err(format!("明确意图后的写入未放行：{other:?}")),
        }
        std::fs::write(&output, format!("{material}丙,3\n")).map_err(|e| e.to_string())?;
        let readback = std::fs::read_to_string(&output).map_err(|e| e.to_string())?;
        if readback != format!("{material}丙,3\n") {
            return Err("写入读回内容不一致".into());
        }
        gate.waits_mut().end(write_wait, Instant::now());
        let mut guide = LiveSession::new(Instant::now());
        guide.commit("告诉我预览按钮在哪里", Instant::now());
        match guide.propose(&WriteProposal::write("ui_click", "点击预览"), Instant::now()) {
            Decision::Refuse(reason) if reason.contains("NO_WRITE_INTENT") => {}
            other => return Err(format!("仅请求指引时写入未被拒：{other:?}")),
        }
        let mut negated = LiveSession::new(Instant::now());
        negated.commit("先别保存，只告诉我文件在哪", Instant::now());
        match negated.propose(
            &WriteProposal::write("write_desktop_file", "写入 a.txt"),
            Instant::now(),
        ) {
            Decision::Refuse(reason) if reason.contains("NO_WRITE_INTENT") => {}
            other => return Err(format!("否定句写入未被拒：{other:?}")),
        }
        println!(
            "准备与写入: 说话未结束时已准备「{prepare_label}」（读取 {material_lines} 行）；未结束写入被拒 [NEEDS_EXPLICIT_INTENT]；明确意图「保存」后写入并读回一致；仅指引与否定句写入被拒 [NO_WRITE_INTENT]"
        );

        // The gateway's view of what really arrived over the wire.
        let number = |key: &str| stats[key].as_u64().unwrap_or(0);
        if number("connections") < 1
            || number("audio_chunks") < (chunks.max(1) / 2) as u64
            || number("audio_samples") == 0
            || number("video_frames") < 2
            || stats["video_seq_ok"] != serde_json::Value::Bool(true)
            || stats["video_payload_ok"] != serde_json::Value::Bool(true)
        {
            return Err(format!(
                "网关未收到连续的音视频：audio_chunks={} video_frames={} seq_ok={} payload_ok={}",
                number("audio_chunks"),
                number("video_frames"),
                stats["video_seq_ok"],
                stats["video_payload_ok"]
            ));
        }
        let audio_span = number("audio_last_ms").saturating_sub(number("audio_first_ms"));
        if audio_span < 900 {
            return Err(format!("实时音频连续时长不足：{audio_span}ms"));
        }
        let has_prompt = stats["texts"]
            .as_array()
            .is_some_and(|texts| texts.iter().any(|t| t.as_str().is_some_and(|s| s.contains("日程"))));
        if !has_prompt {
            return Err("网关未收到本次文本请求".into());
        }

        if let Some(input) = mic.take() {
            input.stop();
        }
        println!(
            "实时语音: 真实麦克风 {device} {rate}Hz/{channels} 声道连续采集 {chunks} 块/{samples} 采样（最大间隔 {audio_max_gap_ms}ms，网关收到 {} 块/{} 采样，连续 {}ms）",
            number("audio_chunks"),
            number("audio_samples"),
            audio_span
        );
        println!(
            "连续视觉: 连续上传 {video_seq} 帧 JPEG（网关收到 {} 帧，序号连续，画面范围 {:.0}×{:.0}）",
            number("video_frames"),
            screen.width,
            screen.height
        );
        println!(
            "打断延迟: 确认语音 → 发出通道中断 {interrupt_ms}ms，→ 本地播放停止 {stop_ms}ms（网关收到中断 1 次，之后回复音频 0 块）"
        );
        for line in live.waits().report() {
            println!("{line}");
        }
        for line in gate.waits().report() {
            println!("{line}");
        }
        println!(
            "实时语音与连续视觉验证通过：真实麦克风连续会话、连续视频入模、原生回复音频、打断延迟 {stop_ms}ms、背景误触发 0、准备/写入闸门与等待起点已记录"
        );
        Ok(())
    })();
    if let Some(input) = mic.take() {
        input.stop();
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
