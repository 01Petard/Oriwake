#![allow(unsafe_op_in_unsafe_fn)]
use crate::{
    connection::Profile,
    session::{Local, Session, classify},
};
use block2::RcBlock;
use objc2::{
    class, msg_send,
    rc::Retained,
    runtime::{AnyObject, AnyProtocol, Bool, ClassBuilder, Sel},
    sel,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use std::{
    cell::RefCell,
    ffi::c_void,
    sync::mpsc::{self, Receiver, Sender},
    time::Instant,
};
mod controls;
mod events;
mod navigation;
use events::UiSender;
mod practice;
mod video;
mod vision_bench;
mod voice;
mod workflow;
type Obj = *mut AnyObject;
const NIL: Obj = std::ptr::null_mut();
fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}
unsafe fn text(o: Obj) -> String {
    if o.is_null() {
        return String::new();
    }
    let x: *const NSString = msg_send![o, stringValue];
    (*x).to_string()
}
unsafe fn set(o: Obj, s: &str) {
    let _: () = msg_send![o,setStringValue:&*ns(s)];
}
unsafe fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}
#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}
#[link(name = "Speech", kind = "framework")]
unsafe extern "C" {}
#[link(name = "ScreenCaptureKit", kind = "framework")]
unsafe extern "C" {}
#[link(name = "Vision", kind = "framework")]
unsafe extern "C" {}
use objc2::rc::Allocated;
enum Event {
    Switch(u64, String, bool, navigation::Reply),
    Practice(practice::Request),
    Test(u64, Result<String, String>),
    Models(u64, Result<Vec<String>, String>),
    Video(u64, Result<usize, &'static str>),
    Speech(u64, Vec<String>, bool),
    StoppedDraft(u64, Vec<String>),
    Auth(u64, bool),
    Listening(u64),
    SpeechError(u64, String),
    Reply(u64, Result<String, String>),
    Plan(u64, Result<crate::task::Plan, String>),
    Notice(u64, crate::task::Notice),
    Completed(u64, Result<String, String>),
    Delta(u64, String),
    Hot,
    Escape,
}
mod island;
use island::Surface;
mod catalog;
mod settings;
mod ui;
use ui::*;
thread_local! {static APP:RefCell<Option<App>>=const{RefCell::new(None)};}
struct App {
    headless: bool,
    w: Obj,
    log: Obj,
    entry: Obj,
    status: Obj,

    settings: settings::Settings,
    overlay: Obj,
    session: Session,
    tx: UiSender,
    rx: Receiver<Event>,
    profile: Profile,
    pid: i32,
    video: Option<video::Stream>,
    vid: u64,
    voice: Option<voice::Listener>,
    mic: u64,
    utterance: Option<voice::Draft>,
    demo: practice::Practice,
    compact: bool,
    island: island::Island,
    resume_voice: Option<Instant>,
    playback: crate::dialogue::Playback,
    restart_after_read: bool,
    echo_tail: Option<Instant>,
    ducked: Option<Instant>,
    final_utterance: bool,
    start: Instant,
    refreshed: Option<Instant>,
    job: Option<workflow::Job>,
    switching: Option<navigation::Switch>,
    suspended: Option<(i32, crate::task::Plan)>,
    yield_button: Obj,
    motion: Option<(Instant, f64)>,
    http: Option<tokio::task::AbortHandle>,
    streaming: bool,
    confirm: Obj,
    listen_button: Obj,
    video_button: Obj,
    last_label: Option<(i32, String)>,
    mic_on: bool,
    last_input: Instant,
    video_pending: bool,
    marker: Option<Instant>,
    esc: Option<Instant>,
    speaker: Obj,
    query: Option<Instant>,
}
unsafe extern "C-unwind" fn action(_: &AnyObject, _: Sel, sender: Obj) {
    let tag: isize = msg_send![sender, tag];
    dispatch(|app| app.handle(tag));
}
fn dispatch(f: impl FnOnce(&mut App)) {
    APP.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut()
            && let Some(a) = slot.as_mut()
        {
            f(a)
        }
    })
}
unsafe fn active() -> i32 {
    let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
    let app: Obj = msg_send![ws, frontmostApplication];
    msg_send![app, processIdentifier]
}
unsafe fn defaults() -> Obj {
    msg_send![class!(NSUserDefaults), standardUserDefaults]
}
impl App {
    unsafe fn add(&self, who: &str, msg: &str) {
        self.fragment(&format!("{who}\n"), true);
        self.append(&format!("{msg}\n\n"));
    }
    unsafe fn append(&self, msg: &str) {
        self.fragment(msg, false)
    }
    unsafe fn fragment(&self, msg: &str, heading: bool) {
        // Style only the appended range. Do not reformat the entire log for each token.
        let store: Obj = msg_send![self.log, textStorage];
        let visible: NSRect = msg_send![self.log, visibleRect];
        let bounds: NSRect = msg_send![self.log, bounds];
        let follow = visible.origin.y + visible.size.height >= bounds.size.height - 16.;
        let font: Obj = msg_send![class!(NSFont),systemFontOfSize:if heading{13f64}else{15f64},weight:if heading{0.4f64}else{0f64}];
        let color: Obj = if heading {
            if msg.starts_with("WaLi") {
                island::ink()
            } else {
                island::muted()
            }
        } else {
            msg_send![class!(NSColor), labelColor]
        };
        let attrs: Obj = msg_send![class!(NSMutableDictionary), dictionary];
        let _: () = msg_send![attrs,setObject:font,forKey:&*ns("NSFont")];
        let _: () = msg_send![attrs,setObject:color,forKey:&*ns("NSColor")];
        let a: Allocated<AnyObject> = msg_send![class!(NSAttributedString), alloc];
        let value: Retained<AnyObject> = msg_send![a,initWithString:&*ns(msg),attributes:attrs];
        let _: () = msg_send![store,appendAttributedString:&*value];
        if follow {
            let _: () = msg_send![self.log,scrollToEndOfDocument:NIL];
        }
    }
    unsafe fn mark(&mut self, f: NSRect) {
        if self.headless {
            return;
        }
        self.finish_transition();
        let win: NSRect = msg_send![self.w, frame];
        let screen = screen_frame();
        if !self.demo.active
            && let Some(origin) = ui::avoid(win, f, screen)
        {
            let _: () = msg_send![self.w,setFrameOrigin:origin];
        }
        let _: () = msg_send![self.overlay,setFrame:f,display:Bool::YES];
        let _: () = msg_send![self.overlay, orderFrontRegardless];
        self.marker = Some(Instant::now());
    }
    unsafe fn clear_target(&mut self) {
        self.clear_confirm();
        self.marker = None;
        self.query = None;
        video::clear_search();
        let _: () = msg_send![self.overlay,orderOut:NIL];
    }
    unsafe fn pause(&mut self) {
        self.cancel_request();
        self.mic_on = false;
        self.utterance = None;
        self.final_utterance = false;
        self.voice = None;
        self.mic += 1;
    }
    unsafe fn stop(&mut self) {
        self.pause();
        self.last_label = None;
        self.vid += 1;
        self.video_pending = false;
        video::stop();
        self.video = None;
        set(self.status, "已停止 · 保留本次对话");
    }
    unsafe fn submit(&mut self, s: String) {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return;
        }
        self.last_input = Instant::now();
        self.start = self.last_input;
        match trimmed.trim_end_matches(['。', '！']) {
            "继续" | "继续操作" if self.suspended.is_some() => {
                self.resume();
                return;
            }
            "暂停" | "停一下" if self.job.is_some() || self.suspended.is_some() => {
                self.takeover(false);
                return;
            }
            _ => {}
        }
        self.cancel_request();
        if self.compact && (!self.mic_on || !self.settings.speak_enabled) {
            self.switch_surface(Surface::Chat)
        }
        self.add("你", trimmed);
        let (goal, plan) = if let Some(g) = ["任务：", "任务:", "任务 "]
            .iter()
            .find_map(|k| trimmed.strip_prefix(k))
        {
            (g.trim_start_matches([' ', ':', '：']), true)
        } else {
            (trimmed, false)
        };
        if goal.is_empty() {
            return set(self.status, "请先输入桌面任务");
        }
        if matches!(
            goal.trim_end_matches('。'),
            "点击它" | "点它" | "帮我点一下" | "点击这个"
        ) {
            if let Some((pid, label)) = self.last_label.clone()
                && pid == self.pid
            {
                return self.literal(crate::task::Op::Press, label);
            }
            return set(self.status, "请先定位按钮，或输入明确的按钮名");
        }
        if self.local_route(goal) {
            return;
        }
        if self.demo.active && !matches!(classify(goal), Local::Stop) {
            return self.desktop(goal, false);
        }
        match classify(goal) {
            Local::Stop => self.stop(),
            Local::Find(_) | Local::Press(_) => {
                self.last_label = None;
                self.desktop(goal, plan);
            }
            _ if plan
                || ["等待", "勾选", "取消勾选"]
                    .iter()
                    .any(|k| goal.starts_with(k)) =>
            {
                self.desktop(goal, plan)
            }
            _ => {
                let (id, h) = self.session.begin(s.clone());
                let p = self.profile.clone();
                let tx = self.tx.clone();
                set(self.status, "正在回答…");
                self.http = Some(crate::model::spawn(async move {
                    let result = p
                        .stream(h, s, |delta| {
                            let _ = tx.send(Event::Delta(id, delta));
                        })
                        .await;
                    let _ = tx.send(Event::Reply(id, result));
                }));
            }
        }
    }
    unsafe fn handle(&mut self, tag: isize) {
        match tag {
            1 | 13 => {
                let mut s = text(self.entry);
                if tag == 13 {
                    if s.trim().is_empty() {
                        set(self.status, "例如：勾选 自动保存，然后定位 完成");
                        return;
                    }
                    s = format!("任务：{s}");
                }
                self.utterance = None;
                self.final_utterance = false;
                self.mic_on = false;
                self.voice = None;
                self.mic += 1;
                set(self.entry, "");
                self.submit(s)
            }
            17 => {
                if self.suspended.is_some() {
                    self.resume()
                } else {
                    self.takeover(false)
                }
            }
            16 => self.toggle_compact(),
            14 => self.toggle_demo(!self.demo.active),
            15 => set(self.demo.result, "预览完成"),
            2 => self.stop(),
            3 => {
                if self.island.state == Surface::Config {
                    return;
                }
                if self.demo.active {
                    self.toggle_demo(false)
                }
                self.stop();
                self.island.back = self.island.state;
                self.settings.reset(&self.profile);
                self.switch_surface(Surface::Config);
            }
            4 => {
                if self.resume_voice.is_some() {
                    self.cancel_request();
                    if self.mic_on {
                        self.resume_mic()
                    }
                    set(self.status, "已打断朗读");
                    return;
                }
                if let Some(v) = &self.voice
                    && self.utterance.is_none()
                    && text(self.entry).is_empty()
                {
                    v.finish_draft();
                }
                self.mic += 1;
                self.save_unfinished();
                self.voice = None;
                self.mic_on = !self.mic_on;
                if self.mic_on {
                    self.last_input = Instant::now();
                    let _: () = msg_send![self.speaker, stopSpeaking];
                    set(self.status, "开启中文听写…");
                    voice::authorize(self.tx.clone(), self.mic)
                } else {
                    set(self.status, "麦克风已关闭")
                }
            }
            5 => {
                if self.demo.active {
                    return set(self.status, "请先退出练习，再开启屏幕感知");
                }
                if self.restart_after_read {
                    self.resume_mic();
                }
                self.vid += 1;
                self.cancel_request();
                video::stop();
                if self.video.take().is_none() && !self.video_pending {
                    self.video_pending = true;
                    set(self.status, "准备主屏视频流…");
                    video::start(self.tx.clone(), self.vid)
                } else {
                    self.video_pending = false;
                    set(self.status, "已停止感知")
                }
            }
            6..=8 | 18..=25 | 100..=103 => self.configure(tag),
            9 => {
                self.stop();
                self.session.reset();
                self.last_label = None;
                let _: () = msg_send![self.log,setString:&*ns("")];
                set(self.entry, "");
                set(self.status, "新对话")
            }
            10 => self.confirm_step(),
            11 => {
                self.stop();
                let app: Obj = msg_send![class!(NSApplication), sharedApplication];
                let _: () = msg_send![app,terminate:NIL];
            }
            12 => {
                self.stop();
                let _: () = msg_send![self.w,orderOut:NIL];
            }
            _ => {}
        }
    }
    unsafe fn tick(&mut self) {
        if self.island.state == Surface::Config {
            self.settings.sync_fields()
        }
        let pid = active();
        self.check_switch(pid);
        if self.switching.is_none()
            && pid > 0
            && pid != std::process::id() as i32
            && pid != self.pid
        {
            self.pid = pid;
            self.last_label = None;
            if (self.job.is_some() || self.suspended.is_some()) && !self.demo.active {
                self.cancel_request();
                set(self.status, "已切换应用，取消桌面任务")
            } else if !self.demo.active {
                self.clear_target();
            }
        }
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Event::Switch(id, name, launch, reply)
                    if id == self.session.revision && self.job.is_some() =>
                {
                    if let Err(e) = self.switch(&name, launch, reply.clone()) {
                        let _ = reply.send(Err(e.into()));
                    }
                }
                Event::Practice(r) => self.demo.respond(r),
                Event::Plan(id, result) if id == self.session.revision => match result {
                    Ok(p) => self.start_plan(p),
                    Err(e) => self.complete(Err(e)),
                },
                Event::Notice(id, n) if id == self.session.revision => self.notice(n),
                Event::Completed(id, r) if id == self.session.revision => self.complete(r),
                Event::Delta(id, d) if self.session.busy && id == self.session.revision => {
                    if !self.streaming {
                        self.fragment("WaLi\n", true);
                        self.streaming = true;
                        set(
                            self.status,
                            &format!(
                                "正在生成 · 首段 {} ms · 可随时停止",
                                self.start.elapsed().as_millis()
                            ),
                        )
                    }
                    self.append(&d);
                    if self.settings.speak_enabled {
                        self.playback.feed(&d, false);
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
                Event::Hot => {
                    let _: () = msg_send![self.w,makeKeyAndOrderFront:NIL];
                }
                Event::Video(id, result) => match result {
                    Ok(handle) if id == self.vid => {
                        self.video_pending = false;
                        self.video = Some(video::accept(handle));
                        set(self.status, "感知已开启 · 仅本地处理")
                    }
                    Ok(handle) => drop(video::Stream(Retained::from_raw(handle as Obj).unwrap())),
                    Err(e) if id == self.vid => {
                        self.video_pending = false;
                        video::stop();
                        set(self.status, e)
                    }
                    _ => {}
                },
                Event::Auth(id, true) if id == self.mic && self.mic_on && self.voice.is_none() => {
                    match voice::listen(self.tx.clone(), id, self.duplex_requested()) {
                        Ok(v) => {
                            let offline = v.offline();
                            self.voice = Some(v);
                            if !offline {
                                self.listening()
                            }
                        }
                        Err(e) => self.speech_failure(e),
                    }
                }
                Event::Auth(id, false) if id == self.mic => {
                    self.speech_failure("请在隐私与安全性中允许麦克风")
                }
                Event::Listening(id) if id == self.mic => self.listening(),
                Event::StoppedDraft(id, words) if id == self.mic && !self.mic_on => {
                    self.stopped_draft(&words)
                }
                Event::SpeechError(id, reason) if id == self.mic && !self.final_utterance => {
                    self.speech_failure(&reason)
                }
                Event::Speech(id, options, done) if id == self.mic && !self.final_utterance => {
                    let s = self.resolve_speech(&options);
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
                    if self.voice.as_ref().is_some_and(|v| v.processed)
                        && (self.resume_voice.is_some()
                            || self
                                .echo_tail
                                .is_some_and(|t| t.elapsed().as_millis() < 900))
                        && self.playback.echo(&s)
                    {
                        if done {
                            self.resume_mic();
                        }
                        continue;
                    }
                    if self.utterance.is_none() {
                        if self.job.is_some() {
                            self.takeover(false)
                        } else if self.suspended.is_none() {
                            self.cancel_request();
                        }
                    }
                    self.last_input = Instant::now();
                    self.show_transcript(s, done);
                }
                Event::Models(id, r) => self.settings.loaded(id, r),
                Event::Test(id, r) => self.settings.finish(id, r),
                Event::Reply(id, r) if self.session.revision == id => match r {
                    Ok(s) => {
                        if self.session.finish(id, &s) {
                            if self.settings.speak_enabled {
                                self.playback
                                    .feed(if self.streaming { "" } else { &s }, true)
                            }
                            if self.streaming {
                                self.append("\n\n");
                                self.streaming = false
                            } else {
                                self.add("WaLi", &s)
                            }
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
            self.final_utterance
                || (self.voice.as_ref().is_some_and(|v| !v.offline())
                    && draft.changed.elapsed().as_millis() > 650)
        }) {
            self.commit_transcript();
        }
        self.input_tick();
        self.playback_tick();
        if self.mic_on && self.last_input.elapsed().as_secs() >= 180 {
            self.pause();
            set(self.status, "已闲置 3 分钟，关闭麦克风")
        }
        self.update_confirm();
        if self.query.is_none()
            && self.job.is_none()
            && self.marker.is_some_and(|t| t.elapsed().as_secs() >= 5)
        {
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
        if self
            .refreshed
            .is_some_and(|t| t.elapsed().as_millis() < 150)
        {
            return;
        }
        self.refreshed = Some(Instant::now());
        self.refresh_surface();
    }
}
pub fn run() {
    unsafe {
        objc2::rc::autoreleasepool(|_| {
            if std::env::args().nth(1).as_deref() == Some("--input-check") {
                return voice::input::diagnostic();
            }
            let app: Obj = msg_send![class!(NSApplication), sharedApplication];
            let _: Bool = msg_send![app,setActivationPolicy:0isize];
            menus(app);
            video::register();
            let mut a = ui::build();
            if std::env::args().nth(1).as_deref() == Some("--check-open-waliapi") {
                return navigation::check_open(&mut a);
            }
            if std::env::args().nth(1).as_deref() == Some("--speech-check") {
                return voice::check_fixture(
                    &mut a,
                    &std::env::args().nth(2).expect("48 kHz mono f32le"),
                );
            }
            if std::env::args().nth(1).as_deref() == Some("--settings-preview") {
                return a.preview_surfaces(&std::env::args().nth(2).expect("folder"));
            }
            a.headless = std::env::args().any(|s| s == "--bench" || s == "--smoke");
            if std::env::args().any(|s| s == "--vision-bench") {
                return vision_bench::bench();
            }
            if std::env::args().any(|s| s == "--bench") {
                return events::bench(a);
            }
            a.tick();
            if std::env::args().any(|x| x == "--smoke") {
                a.settings.speak_enabled = false;
                a.settings.smoke();
                voice::smoke_pcm();
                a.handle(9);
                a.toggle_compact();
                a.toggle_compact();
                let test = a.session.begin("你好".into()).0;
                a.tx.send(Event::Delta(test, "你好".into())).unwrap();
                a.tx.send(Event::Reply(test, Ok("你好".into()))).unwrap();
                a.tick();
                assert!(!a.streaming && !a.session.busy);
                a.demo.active = true;
                a.submit("勾选 自动保存，然后点击 预览，然后等待 预览完成".into());
                let start = Instant::now();
                let mut confirmations = 0;
                while a.job.is_some() && start.elapsed().as_secs() < 4 {
                    a.tick();
                    let enabled: Bool = msg_send![a.confirm, isEnabled];
                    if enabled.as_bool() {
                        a.confirm_step();
                        confirmations += 1;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                assert_eq!(confirmations, 2);
                assert_eq!(text(a.demo.result), "预览完成");
                assert!(text(a.status).contains("已处理 3 步"));
                println!("3-step practice verified");
                a.submit("切换到 Safari，然后点击 预览".into());
                assert!(a.job.is_none() && a.switching.is_none());
                assert!(text(a.status).contains("退出练习"));
                a.submit("定位 自动保存，然后定位 预览".into());
                let start = Instant::now();
                while a.job.is_some() && start.elapsed().as_secs() < 2 {
                    a.tick();
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                assert_eq!(a.last_label.as_ref().map(|x| x.1.as_str()), Some("预览"));
                a.submit("点击它".into());
                let start = Instant::now();
                while start.elapsed().as_secs() < 2 {
                    a.tick();
                    let enabled: Bool = msg_send![a.confirm, isEnabled];
                    if enabled.as_bool() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                assert!(text(a.status).contains("点击「预览」"));
                a.stop();
                assert!(a.last_label.is_none());
                println!("follow-up confirmation and isolated practice verified");
                let old = a.session.begin("上一轮".into()).0;
                a.tx.send(Event::Speech(a.mic, vec!["定位 预览".into()], false))
                    .unwrap();
                a.tx.send(Event::Reply(old, Ok("过时回答".into()))).unwrap();
                a.tick();
                assert!(!a.session.busy && a.utterance.is_some() && a.session.revision != old);
                a.stop();
                println!("partial speech interrupts previous answer");
                set(a.entry, "");
                a.tx.send(Event::Speech(a.mic, vec!["点击".into()], false))
                    .unwrap();
                a.tick();
                assert_eq!(text(a.entry), "点击");
                set(a.entry, "我的修改");
                a.tx.send(Event::Speech(a.mic, vec!["点击预览".into()], true))
                    .unwrap();
                a.tick();
                assert_eq!(text(a.entry), "我的修改");
                assert!(a.job.is_none() && a.utterance.is_none());
                println!("inline transcript verified, manual edits override late speech");
                for existing in ["", "手写内容"] {
                    set(a.entry, existing);
                    let id = a.mic;
                    a.tx.send(Event::Speech(id, vec!["点击预".into()], false))
                        .unwrap();
                    a.tx.send(Event::SpeechError(id, "请重新开麦 · 1101".into()))
                        .unwrap();
                    a.tx.send(Event::Speech(id, vec!["点击预览".into()], true))
                        .unwrap();
                    a.tick();
                    assert_eq!(
                        text(a.entry),
                        if existing.is_empty() {
                            "点击预"
                        } else {
                            existing
                        }
                    );
                    assert!(a.job.is_none() && !a.mic_on && a.utterance.is_none());
                    assert!(text(a.status).contains("1101"));
                }
                set(a.entry, "");
                println!("speech errors preserve drafts and reject stale finals");

                a.submit("等待 不存在".into());
                a.moving(8., 0.);
                assert!(a.suspended.is_some() && a.job.is_none());
                a.handle(17);
                assert!(a.suspended.is_none() && a.job.is_some());
                a.stop();
                a.tick();
                assert!(a.job.is_none() && a.suspended.is_none());
                println!("takeover, resume, stop verified");
                a.demo.active = true;
                a.submit("取消勾选 自动保存，然后点击 预览".into());
                let start = Instant::now();
                while start.elapsed().as_secs() < 2 {
                    a.tick();
                    let enabled: Bool = msg_send![a.confirm, isEnabled];
                    if enabled.as_bool() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(3));
                }
                let enabled: Bool = msg_send![a.confirm, isEnabled];
                assert!(enabled.as_bool());
                a.handle(17);
                a.confirm_step();
                a.tick();
                let checked: isize = msg_send![a.demo.check, state];
                assert_eq!(checked, 1);
                assert!(a.suspended.is_some());
                a.stop();
                a.demo.active = false;
                println!("stale confirmation blocked");
                a.demo.active = false;
                a.handle(6);
                a.add("测试", "初始化");
                a.stop();
                a.tick();
                println!("native UI initialized");
                return;
            }
            let w = a.w;
            let delegate: Obj = msg_send![a.entry, target];
            let _: () = msg_send![app,setDelegate:delegate];
            let tx = a.tx.clone();
            APP.with(|s| *s.borrow_mut() = Some(a));
            let timer = RcBlock::new(move |_: Obj| dispatch(|a| a.tick()));
            let _: Obj = msg_send![class!(NSTimer),scheduledTimerWithTimeInterval:0.025f64,repeats:Bool::YES,block:&*timer];
            // Global mouse events contain no keyboard text. Do not enqueue high-frequency motion.
            let mouse = RcBlock::new(move |e: Obj| {
                let kind: usize = msg_send![e, type];
                dispatch(|a| {
                    if kind == 5 {
                        if a.job.is_some() {
                            let dx: f64 = msg_send![e, deltaX];
                            let dy: f64 = msg_send![e, deltaY];
                            a.moving(dx, dy)
                        }
                    } else {
                        a.takeover(false)
                    }
                });
            });
            let mask: usize =
                (1 << 1) | (1 << 3) | (1 << 5) | (1 << 6) | (1 << 7) | (1 << 22) | (1 << 25);
            let _: Obj = msg_send![class!(NSEvent),addGlobalMonitorForEventsMatchingMask:mask,handler:&*mouse];
            let global = RcBlock::new(move |e: Obj| {
                let code: u16 = msg_send![e, keyCode];
                let flags: usize = msg_send![e, modifierFlags];
                if code != 49 || flags & 0x60000 != 0x60000 {
                    dispatch(|a| a.takeover(false));
                }
                if code == 53 {
                    let _ = tx.send(Event::Escape);
                }
                if code == 49 && flags & 0x60000 == 0x60000 {
                    let _ = tx.send(Event::Hot);
                }
            });
            let _: Obj = msg_send![class!(NSEvent),addGlobalMonitorForEventsMatchingMask:1024usize,handler:&*global];
            let local = RcBlock::new(move |e: Obj| -> Obj {
                let code: u16 = msg_send![e, keyCode];
                let flags: usize = msg_send![e, modifierFlags];
                if code == 53 {
                    dispatch(|a| {
                        if a.island.state == Surface::Config {
                            a.configure(18);
                            return;
                        }
                        if a.esc.is_some_and(|t| t.elapsed().as_secs() < 1) {
                            a.stop();
                            a.esc = None
                        } else {
                            a.esc = Some(Instant::now())
                        }
                    });
                    return NIL;
                }
                if flags & 0x100000 != 0 {
                    match code {
                        47 => dispatch(|a| a.handle(17)),
                        2 => dispatch(|a| {
                            if a.island.state != Surface::Config {
                                a.handle(4)
                            }
                        }),
                        12 => dispatch(|a| a.handle(11)),
                        43 => dispatch(|a| a.handle(3)),
                        _ => return e,
                    }
                    return NIL;
                }
                dispatch(|a| a.takeover(false));
                e
            });
            let _: Obj = msg_send![class!(NSEvent),addLocalMonitorForEventsMatchingMask:1024usize,handler:&*local];
            let _: () = msg_send![w,makeKeyAndOrderFront:NIL];
            let _: () = msg_send![app,activateIgnoringOtherApps:Bool::YES];
            let _: () = msg_send![app, run];
        })
    }
}
