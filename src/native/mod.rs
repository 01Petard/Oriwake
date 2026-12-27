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
mod archive;
use crate::history::Item;
mod controls;
mod conversation;
mod input_router;
mod doubao_voice;
mod events;
mod launch_request;
mod navigation;
mod permissions;
use events::UiSender;
mod practice;
mod tracking;
mod video;
mod vision_bench;
mod voice;
mod workflow;
pub(crate) use workflow::BROWSER_SEARCH_READ_MARKER;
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
    Resource(
        u64,
        crate::task::Cancel,
        navigation::Resource,
        crate::coordinator::ActionLease,
        navigation::Reply,
    ),
    Switch(
        u64,
        crate::task::Cancel,
        String,
        bool,
        Option<String>,
        crate::coordinator::ActionLease,
        navigation::Reply,
    ),
    Practice(practice::Request),
    Test(u64, Result<String, String>),
    Models(u64, Result<Vec<String>, String>),
    Video(u64, video::CaptureToken, Result<usize, &'static str>),
    Speech(u64, Vec<String>, bool),
    Doubao(u64, crate::realtime::doubao::VoiceEvent),
    StoppedDraft(u64, Vec<String>),
    Auth(u64, bool),
    Listening(u64),
    SpeechError(u64, String),
    Reply(u64, Result<String, String>),
    Plan(u64, Result<crate::task::Plan, String>),
    Notice(u64, crate::task::Notice),
    ScopedNotice(u64, crate::task::Cancel, crate::task::Notice),
    VerifiedCalculation(u64, crate::task::Cancel, String),
    Completed(u64, Result<String, String>),
    SessionCheckpoint(u64, crate::task::Cancel, Sender<Result<(), String>>),
    AgentCompleted(u64, Result<crate::harness::TaskAnswer, String>),
    Delta(u64, String),
    AgentLog(u64, String, String),
    AgentCapture(u64, crate::task::Cancel, navigation::Reply),
    Usage(u64, u64, u64),
    DoubaoRoute(u64, u64, Result<doubao_voice::VoiceRoute, String>),
    InputDecision(u64, Option<crate::coordinator::TaskId>, String, Result<input_router::Decision, String>),
    ConversationDelta(u64, String),
    ConversationReply(u64, Result<(String, crate::model::Usage), String>),
    Hot,
    Escape,
}
mod island;
use island::Surface;
mod catalog;
mod settings;
mod transcript;
mod ui;
use ui::*;
thread_local! {static APP:RefCell<Option<App>>=const{RefCell::new(None)};}
// File-triggered end-to-end test channel: a plain text spec lists desktop
// tasks ("TASK <指令>" lines) and a report path; the running (TCC-trusted)
// instance picks it up in tick(), executes each task through the normal
// pipeline and appends outcomes to the report. Lets automated tests drive
// real desktop operations without voice input, which `open --args` cannot
// provide because LaunchServices app prewarming drops argv.
struct RunChannel {
    tasks: Vec<String>,
    report: std::path::PathBuf,
    waiting: Option<Instant>,
    begin: Instant,
}
const RUN_TRIGGER: &str = "/tmp/wali-run.txt";
fn append_report(path: &std::path::Path, line: &str) {
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}
struct App {
    headless: bool,
    w: Obj,
    log: Obj,
    archive: archive::Archive,
    transcript: RefCell<transcript::Transcript>,
    entry: Obj,
    status: Obj,

    settings: settings::Settings,
    access: permissions::Access,
    overlay: Obj,
    session: Session,
    tx: UiSender,
    rx: Receiver<Event>,
    profile: Profile,
    pid: i32,
    video: Option<video::Stream>,
    vid: u64,
    capture: video::CaptureOwnership,
    voice: Option<voice::Listener>,
    mic: u64,
    utterance: Option<voice::Draft>,
    demo: practice::Practice,
    compact: bool,
    island: island::Island,
    resume_voice: Option<Instant>,
    playback: crate::dialogue::Playback,
    duplex: crate::realtime::Duplex,
    restart_after_read: bool,
    echo_tail: Option<Instant>,
    final_utterance: bool,
    start: Instant,
    refreshed: Option<Instant>,
    job: Option<workflow::Job>,
    run_channel: Option<RunChannel>,
    switching: Option<navigation::Switch>,
    suspended: Option<(i32, crate::resume::Suspended)>,
    // Agent snapshot kept while a resume waits for a permission grant.
    resume_carry: Option<(i32, crate::resume::AgentState)>,
    // Set when real user input took the desktop back mid-task, so the closing
    // outcome can report a takeover instead of a plain failure.
    taken_over: bool,
    motion: Option<(Instant, f64)>,
    http: Option<tokio::task::AbortHandle>,
    streaming: bool,
    confirm: Obj,
    listen_button: Obj,
    last_label: Option<(i32, String)>,
    last_reply: Option<String>,
    last_turn_was_conversation: bool,
    last_action: Option<String>,
    last_calculation: Option<String>,
    last_search: Option<String>,
    last_utterance: Option<(String, Instant)>,
    unmatched_app: Option<String>,
    mic_on: bool,
    last_input: Instant,
    agent_capture: Option<(crate::task::Cancel, navigation::Reply)>,
    marker: Option<Instant>,
    esc: Option<Instant>,
    reader: voice::Reader,
    doubao_player: voice::PcmPlayer,
    doubao_ready: bool,
    doubao_text: String,
    doubao_turn: doubao_voice::VoiceTurn,
    voice_routing: doubao_voice::VoiceRouting,
    doubao_tool: Option<doubao_voice::PendingTool>,
    query: Option<Instant>,
    agent_steps: usize,
    run_prompt: u64,
    run_completion: u64,
    conversation: conversation::Channel,
    input_router: input_router::Router,
    task_activity: String,
    attention: crate::attention::Attention,
    attention_clock: Instant,
    guidance: crate::guidance::Session,
    history_delete_pending: bool,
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

// 统一日志出口（Console.app / log stream 可查）。panic 这类没有持久 UI
// 痕迹的故障必须落到系统日志，否则崩溃后无从定位。
unsafe extern "C" {
    fn NSLog(format: Obj, ...);
}
pub(super) fn nslog_line(text: &str) {
    let Ok(line) = std::ffi::CString::new(text.to_owned()) else {
        return;
    };
    unsafe {
        let s: Obj = msg_send![class!(NSString), stringWithUTF8String: line.as_ptr()];
        let fmt: Obj = msg_send![class!(NSString),
            stringWithUTF8String: b"%@\n".as_ptr().cast::<std::ffi::c_char>()];
        NSLog(fmt, s);
    }
}

// 主线程事件回调不可跨 FFI unwind，任何 panic 都会直接 abort 整个应用
// （2026-12-27 15:13 崩溃实例）。全局钩子把 panic 位置和消息写进系统日志
// 与 stderr；事件回调另有 catch_unwind 兜底保住会话。
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let payload = info.payload();
        let message = if let Some(s) = payload.downcast_ref::<&str>() {
            (*s).to_owned()
        } else if let Some(s) = payload.downcast_ref::<String>() {
            s.clone()
        } else {
            "unknown panic payload".to_owned()
        };
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_owned());
        let text = format!("[wali-panic] {message} @ {location}");
        eprintln!("{text}");
        nslog_line(&text);
    }));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FrontOwner {
    pub pid: i32,
    pub policy: isize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FrontOwners {
    pub frontmost: Option<FrontOwner>,
    pub menu_bar: Option<FrontOwner>,
}

impl FrontOwners {
    pub(super) fn resolved(&self) -> Option<FrontOwner> {
        // `frontmostApplication` can be an accessory/agent process (for
        // example Universal Control) while a regular app still owns the menu
        // bar and receives user input. Prefer only a regular menu-bar owner
        // when that shadowing process is not a normal app. If both are regular
        // apps, the reported frontmost app remains authoritative.
        let Some(front) = self.frontmost else {
            return self.menu_bar.filter(|owner| owner.policy == 0);
        };
        if front.policy == 0 {
            return Some(front);
        }
        match self.menu_bar {
            Some(menu) if menu.policy == 0 => Some(menu),
            _ => Some(front),
        }
    }

    pub(super) fn resolved_pid(&self) -> i32 {
        self.resolved().map_or(0, |owner| owner.pid)
    }
}

unsafe fn front_owner(app: Obj) -> Option<FrontOwner> {
    if app.is_null() {
        return None;
    }
    let pid: i32 = msg_send![app, processIdentifier];
    if pid <= 0 {
        return None;
    }
    let policy: isize = msg_send![app, activationPolicy];
    Some(FrontOwner { pid, policy })
}

pub(super) unsafe fn front_owners() -> FrontOwners {
    let ws: Obj = msg_send![class!(NSWorkspace), sharedWorkspace];
    if ws.is_null() {
        return FrontOwners {
            frontmost: None,
            menu_bar: None,
        };
    }
    let frontmost: Obj = msg_send![ws, frontmostApplication];
    let menu: Obj = msg_send![ws, menuBarOwningApplication];
    FrontOwners {
        frontmost: front_owner(frontmost),
        menu_bar: front_owner(menu),
    }
}

pub(super) unsafe fn active() -> i32 {
    front_owners().resolved_pid()
}

// Minimal diagnostics for foreground failures. Never include titles, text,
// bundle ids, URLs, or other user content.
pub(super) unsafe fn foreground_diagnostics(target: i32) -> serde_json::Value {
    let owners = front_owners();
    let owner = |value: Option<FrontOwner>| {
        value.map_or((serde_json::Value::Null, serde_json::Value::Null), |o| {
            (serde_json::json!(o.pid), serde_json::json!(o.policy))
        })
    };
    let (front_pid, front_policy) = owner(owners.frontmost);
    let (menu_pid, menu_policy) = owner(owners.menu_bar);
    serde_json::json!({
        "target_pid": target,
        "frontmost_pid": front_pid,
        "frontmost_policy": front_policy,
        "menu_bar_pid": menu_pid,
        "menu_bar_policy": menu_policy,
        "resolved_pid": owners.resolved_pid()
    })
}
unsafe fn defaults() -> Obj {
    msg_send![class!(NSUserDefaults), standardUserDefaults]
}
impl App {
    unsafe fn add(&self, who: &str, msg: &str) {
        self.fragment(&format!("{who}\n"), true);
        self.append(&format!("{msg}\n\n"));
        self.transcript.borrow_mut().push(who, msg);
        if who != "听写草稿 · 未发送" && who != "智能体 · 任务" {
            self.remember_item(Item::Line(who.into(), msg.into()));
        }
    }
    pub(super) unsafe fn clear_log(&mut self) {
        let _: () = msg_send![self.log,setString:&*ns("")];
        self.transcript.borrow_mut().clear();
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
        self.attention.reset();
        self.cancel_request();
        self.doubao_reset();
        self.mic_on = false;
        self.utterance = None;
        self.final_utterance = false;
        self.voice = None;
        self.mic += 1;
    }
    // Barge-in stops the spoken/streamed front-end answer only. The session
    // and any background task keep running, matching the two execution paths.
    unsafe fn interrupt_playback(&mut self) {
        if self.duplex.active_reply().is_some() {
            self.duplex.barge_in();
        }
        self.playback = crate::dialogue::Playback::default();
        self.resume_voice = None;
        self.restart_after_read = false;
        self.reader.stop();
        if let Some(client) = self.doubao_client() {
            client.cancel();
        }
        self.doubao_player.stop();
    }
    // The single entry point for spoken replies, keeping the duplex seam in
    // sync: whenever playback has speakable work (buffered or queued) the
    // answering side holds an active reply the recognizer can interrupt.
    unsafe fn feed_reply(&mut self, text: &str, done: bool) {
        // 豆包全双工模式下由豆包直接说话，本机 TTS 不再抢麦。
        if self.doubao_live() {
            return;
        }
        if !text.is_empty() && self.settings.speak_enabled {
            self.reader.prewarm();
        }
        self.playback.feed(text, done);
        if self.playback.has_pending() || self.resume_voice.is_some() {
            self.duplex.reply(text);
        }
    }
    unsafe fn stop(&mut self) {
        self.interrupt_playback();
        self.pause();
        self.session.clear_queue();
        self.last_label = None;
        self.stop_all_capture();
        set(self.status, "已停止 · 保留本次对话");
    }
    unsafe fn begin_capture(&mut self, owner: video::CaptureOwner) -> video::CaptureToken {
        self.vid = self.vid.saturating_add(1);
        let token = video::CaptureToken::next();
        let previous = self.capture.begin(owner, token);
        if let Some(previous) = previous {
            video::stop_token(previous);
        }
        // Dropping an old stream stops only the native object represented by
        // its own token. It cannot retire the newly selected capture.
        self.video = None;
        video::start(self.tx.clone(), self.vid, token);
        token
    }
    fn video_request(&self, owner: video::CaptureOwner) -> video::CaptureRequest {
        self.capture.request(owner)
    }
    unsafe fn stop_all_capture(&mut self) {
        if let Some((_, reply)) = self.agent_capture.take() {
            let _ = reply.send(Err("已取消".into()));
        }
        if let Some(token) = self.capture.stop_all() {
            video::stop_token(token);
        }
        self.video = None;
    }
    unsafe fn stop_task_capture(&mut self) {
        if let Some((_, reply)) = self.agent_capture.take() {
            let _ = reply.send(Err("已取消".into()));
        }
        let Some(token) = self.capture.stop_task() else {
            return;
        };
        video::stop_token(token);
        if self
            .video
            .as_ref()
            .is_some_and(|stream| stream.token() == token)
        {
            self.video = None;
        }
    }
    fn release_agent_capture(&mut self, result: Result<i32, String>) {
        if let Some((token, reply)) = self.agent_capture.take() {
            let _ = reply.send(match token.check() {
                Ok(_) => result,
                Err(error) => Err(error),
            });
        }
    }
    unsafe fn stop_task(&mut self) {
        // The stop square and spoken stop control the current task. Mic-off
        // remains a separate control so a follow-up can arrive immediately.
        if !self.mic_on {
            return self.stop();
        }
        self.interrupt_playback();
        self.cancel_request();
        self.session.clear_queue();
        self.last_label = None;
        self.save_unfinished();
        if self.voice.is_none() {
            self.resume_mic();
        }
        self.last_input = Instant::now();
        if self.mic_on {
            self.attention.open(self.attention_clock.elapsed());
        }
        set(self.status, "已停止任务 · 可以继续说");
        self.doubao_return_pending("已收到用户的停止指令，桌面任务已中止。");
    }
    // Classify an utterance against what is running and route it: noise is
    // dropped, follow-ups queue behind the active task, corrections replace it.
    unsafe fn route_input(&mut self, shown: String, from_queue: bool) {
        self.route_input_from(shown, from_queue, if from_queue { "queue" } else { "text" });
    }
    unsafe fn route_input_from(&mut self, shown: String, from_queue: bool, source: &str) {
        let trimmed = shown.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        self.session.journal().record(self.job.as_ref().map(|job| job.task_id.get()), crate::session::events::Fact::Input {
            source: source.into(), text: trimmed.clone(),
        });

        // New input is a barge-in: any new content typed or spoken during
        // reading stops the current speech at once before it is handled.
        // Speed and annotation controls are not conversation and keep reading.
        let guidance_command = crate::guidance::parse(&trimmed);
        let control_only = matches!(
            guidance_command.as_ref(),
            Some(
                crate::guidance::Command::ClearAnnotation
                    | crate::guidance::Command::ActionSpeed(_)
                    | crate::guidance::Command::ModelSpeed(_)
                    | crate::guidance::Command::Annotations(_)
            )
        );
        if !control_only && (self.resume_voice.is_some() || self.playback.has_pending()) {
            self.interrupt_playback();
            set(self.status, "已打断朗读");
        }
        let dataflow_command = crate::dataflow::parse_command(&trimmed);
        let confirming_history = self.history_delete_pending
            && matches!(
                dataflow_command,
                Some(crate::dataflow::Command::ConfirmDeleteHistory)
            );
        if self.history_delete_pending && !confirming_history {
            self.history_delete_pending = false;
        }
        if let Some(command) = guidance_command {
            let handle = match command {
                crate::guidance::Command::Continue => self.suspended.is_some(),
                _ => true,
            };
            if handle {
                self.guidance.task_active = self.job.is_some();
                self.guidance.queue = self.session.queued() as u32;
                self.guidance.suspended = self.suspended.is_some();
                let effect = self.guidance.route(&trimmed);
                if !matches!(effect, crate::guidance::Effect::Ignored) {
                    self.route_guidance(effect, &trimmed, from_queue);
                    return;
                }
            }
        }
        if let Some(command) = dataflow_command {
            if !from_queue {
                self.add("你", &trimmed);
            }
            self.route_dataflow(command);
            return;
        }
        if crate::attention::silence(crate::attention::invocation(&trimmed).unwrap_or(&trimmed)) {
            if !from_queue {
                self.add("你", &trimmed);
            }
            self.cancel_conversation();
            self.interrupt_playback();
            set(self.status, "已停止朗读 · 任务状态保持");
            return;
        }
        // A pending confirmation is answered only by the user's own reply.
        // Window, page and file text never reach this path.
        if self.job.is_none()
            && self.approval_pending()
            && crate::approval::is_confirmation(&trimmed)
        {
            if !from_queue {
                self.add("你", &trimmed);
            }
            self.resume();
            return;
        }
        use crate::intent::{self, Act};
        let act = intent::classify(&trimmed);
        let task_active = self.job.is_some();
        let busy = task_active || self.suspended.is_some();
        let replying = (self.session.busy || self.conversation.session.busy) && !busy;
        if !busy && !replying {
            self.start = Instant::now();
        }
        if !self.demo.active && !matches!(act, Act::Stop | Act::Pause | Act::Resume | Act::Filler) {
            if !from_queue { self.add("你", &trimmed); }
            if busy || self.input_router.busy() {
                self.route_during_task(trimmed);
            } else {
                self.route_new_request(&trimmed);
            }
            return;
        }
        match act {
            Act::Filler => {
                set(
                    self.status,
                    if busy || replying {
                        "已忽略 · 杂音，任务继续"
                    } else {
                        "已忽略 · 杂音"
                    },
                );
            }
            Act::Ack if busy || replying => {
                set(self.status, "已忽略 · 附和声，任务继续");
            }
            Act::Ack => {
                self.last_input = Instant::now();
                if !from_queue {
                    self.add("你", &trimmed);
                }
                self.local_answer(if intent::is_greeting(&trimmed) {
                    "你好，我是 WaLi。可以直接让我打开应用、操作窗口，或者提问。"
                } else {
                    "好的。"
                });
            }
            Act::Stop => self.stop_task(),
            Act::Pause => {
                if busy {
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    self.takeover("收到暂停指令");
                    if self.suspended.is_some() {
                        set(self.status, "已暂停 · 输入“继续”后重新定位");
                    }
                } else if replying {
                    self.cancel_request();
                    set(self.status, "已停止回答 · 可以继续提问");
                } else {
                    set(self.status, "当前没有正在进行的任务");
                }
            }
            Act::Resume => {
                if self.suspended.is_some() {
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    self.resume();
                    return;
                }
                if !busy && !replying && self.session.has_queued() {
                    return;
                }
                if busy || replying {
                    set(self.status, "正在处理，请稍候或说“停止”");
                    return;
                }
                if !from_queue {
                    self.add("你", &trimmed);
                }
                if !self.demo.active {
                    return self.route_new_request(&trimmed);
                }
                if self.last_turn_was_conversation {
                    return self.start_conversation(
                        "用户说“继续”。沿用上文接着回答尚未讲完的内容；若上一条回答已完整，简短询问想继续哪方面。不要重复或编造之前的对话。",
                    );
                }
                self.local_answer("当前没有需要继续的任务。");
            }
            Act::Correction(rest) => {
                if self
                    .job
                    .as_ref()
                    .is_some_and(|job| job.supplement(&trimmed))
                {
                    self.session.clear_queue();
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    set(self.status, "已收到更正 · 正在取消旧计划并重新规划");
                    return;
                }
                if busy || replying {
                    let old = self
                        .job
                        .as_ref()
                        .and_then(|j| j.goal.clone())
                        .or_else(|| self.suspended.as_ref().map(|(_, p)| p.summary()));
                    if let Some(old) = old {
                        self.session.note_correction(&old, &trimmed);
                    }
                    self.session.clear_queue();
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    self.cancel_request();
                    self.suspended = None;
                    if rest.trim().is_empty() {
                        set(self.status, "已停止 · 请告诉我应该怎么改");
                        return;
                    }
                    self.add("改口", &format!("按新要求执行：{}", rest.trim()));
                    set(self.status, "已改口 · 正在按新要求执行");
                    return self.route_new_request(&rest);
                }
                if rest.trim().is_empty() {
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    return self.route_new_request(&trimmed);
                }
                if !from_queue {
                    self.add("你", &trimmed);
                }
                self.route_new_request(&rest);
            }
            Act::Next(text) => {
                if task_active {
                    let cleaned = intent::strip_connector(&text);
                    self.session.enqueue(trimmed.clone(), cleaned.clone());
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    self.add(
                        "队列",
                        &format!(
                            "已排入第 {} 项 · 当前任务完成后按顺序执行：{}",
                            self.session.queued(),
                            cleaned
                        ),
                    );
                    set(
                        self.status,
                        &format!("已加入队列 · 还有 {} 项待执行", self.session.queued()),
                    );
                    return;
                }
                if !from_queue {
                    self.add("你", &trimmed);
                }
                let cleaned = intent::strip_connector(&text);
                self.route_new_request(&cleaned);
            }
            Act::Chat(_) if busy && crate::intent::progress_question(&trimmed) => {
                if !from_queue {
                    self.add("你", &trimmed);
                }
                let progress = self.task_progress();
                self.conversation_answer(&progress, crate::model::Usage::default(), 0.);
            }
            Act::Chat(_)
                if crate::intent::concurrent_question(&trimmed)
                    && (busy || self.conversation.session.busy) =>
            {
                if !from_queue {
                    self.add("你", &trimmed);
                }
                self.start_conversation(&trimmed);
            }
            ref act
                if (matches!(act, Act::Chat(_))
                    || matches!(act, Act::Task(core) if intent::task_delivery_follow_up(core)))
                    && self
                        .job
                        .as_ref()
                        .is_some_and(|job| job.supplement(&trimmed)) =>
            {
                if !from_queue {
                    self.add("你", &trimmed);
                }
                set(self.status, "已收到补充 · 按更新后的目标继续");
            }
            Act::Task(_) | Act::Chat(_) => {
                if task_active {
                    self.session.enqueue(trimmed.clone(), trimmed.clone());
                    if !from_queue {
                        self.add("你", &trimmed);
                    }
                    self.add(
                        "队列",
                        &format!(
                            "已排入第 {} 项 · 当前任务完成后按顺序执行",
                            self.session.queued()
                        ),
                    );
                    set(
                        self.status,
                        &format!("已加入队列 · 还有 {} 项待执行", self.session.queued()),
                    );
                    return;
                }
                if !from_queue {
                    self.add("你", &trimmed);
                }
                self.route_new_request(&trimmed);
            }
        }
    }
    unsafe fn run_channel_tick(&mut self) {
        if self.run_channel.is_none() {
            let Ok(spec) = std::fs::read_to_string(RUN_TRIGGER) else {
                return;
            };
            let mut tasks = Vec::new();
            let mut report = std::path::PathBuf::from("/tmp/wali-run-report.txt");
            for line in spec.lines() {
                if let Some(t) = line.strip_prefix("TASK ") {
                    tasks.push(t.to_string());
                } else if let Some(p) = line.strip_prefix("REPORT ") {
                    report = p.into();
                } else if let Some(d) = line.strip_prefix("AXDUMP ") {
                    // AXDUMP <pid> <limit> <needle> <out> — tree diagnostics
                    // from the trusted instance, where shell runs lack AX.
                    let t: Vec<&str> = d.splitn(4, ' ').collect();
                    let pid: i32 = t.first().and_then(|s| s.parse().ok()).unwrap_or(0);
                    let limit: usize = t.get(1).and_then(|s| s.parse().ok()).unwrap_or(4000);
                    if pid > 0 {
                        controls::dump_tree(
                            pid,
                            limit,
                            t.get(2).copied().unwrap_or(""),
                            t.get(3).copied(),
                        );
                    }
                } else if let Some(p) = line.strip_prefix("PID ") {
                    // Seed the addressed app directly: AX operations do not
                    // need the frontmost verification that 切换到 performs,
                    // which cannot pass while the screen is locked.
                    if let Ok(pid) = p.trim().parse::<i32>()
                        && pid > 0
                    {
                        self.pid = pid;
                    }
                } else if line.trim() == "END" {
                    break;
                }
            }
            if tasks.is_empty() {
                let _ = std::fs::remove_file(RUN_TRIGGER);
                return;
            }
            let _ = std::fs::remove_file(RUN_TRIGGER);
            // A run-channel batch is a fresh end-to-end verification. Reset
            // all in-memory dialogue and reply state so a report cannot inherit
            // an old calculator answer, search result, transcript or queued
            // session from the GUI history. Do not touch the user's archive.
            self.session.reset();
            self.conversation.session.reset();
            self.last_reply = None;
            self.last_action = None;
            self.last_calculation = None;
            self.last_turn_was_conversation = false;
            self.last_search = None;
            self.last_utterance = None;
            self.last_label = None;
            self.clear_log();
            let _ = std::fs::write(&report, format!("== 开始 {} 项任务\n", tasks.len()));
            self.run_channel = Some(RunChannel {
                tasks,
                report,
                waiting: None,
                begin: Instant::now(),
            });
            return;
        }
        if self.job.is_some()
            || self.switching.is_some()
            || self.conversation.session.busy
            || self.session.busy
        {
            return;
        }
        let Some(mut ch) = self.run_channel.take() else {
            return;
        };
        if let Some(started) = ch.waiting.take() {
            append_report(
                &ch.report,
                &format!(
                    "   用时{}ms 「{}」\n",
                    started.elapsed().as_millis(),
                    text(self.status)
                ),
            );
            if let Some((_, label)) = &self.last_label {
                append_report(&ch.report, &format!("   定位: {label}\n"));
            }
            self.last_label = None;
            if let Some(reply) = self.last_reply.take()
                && reply.trim() != text(self.status)
            {
                append_report(&ch.report, &format!("   回复: {}\n", reply.trim()));
            }
        }
        if let Some(task) = ch.tasks.first().cloned() {
            append_report(&ch.report, &format!("== 任务 {task}\n"));
            ch.tasks.remove(0);
            self.submit(task);
            ch.waiting = Some(Instant::now());
            self.run_channel = Some(ch);
        } else {
            let log: *const NSString = msg_send![self.log, string];
            append_report(
                &ch.report,
                &format!(
                    "== 应用日志\n{}\n== 完成 总耗时{}ms\n",
                    (*log).to_string(),
                    ch.begin.elapsed().as_millis()
                ),
            );
        }
    }
    unsafe fn submit(&mut self, s: String) {
        self.route_input(s, false);
    }
    // Text and local ASR share the model-first entry. Explicit controls are
    // handled before this point; demo fixtures keep their local runner.
    unsafe fn route_new_request(&mut self, goal: &str) {
        if self.demo.active {
            return self.dispatch(goal, false);
        }
        self.cancel_execution();
        self.last_utterance = None;
        self.last_input = Instant::now();
        self.start = self.last_input;
        self.start_agent(goal);
    }
    // Run the next queued follow-up once nothing is running, replying or paused.
    unsafe fn advance_queue(&mut self) {
        if self.job.is_some()
            || self.suspended.is_some()
            || self.session.busy
            || self.streaming
            || self.island.state == Surface::Config
        {
            return;
        }
        if self.input_router.busy() { return; }
        let Some((_, text)) = self.session.next_queued() else {
            return;
        };
        if crate::intent::is_ignorable(&text) {
            return;
        }
        self.add("队列", &format!("接着执行：{text}"));
        set(self.status, "正在执行队列中的下一项…");
        self.route_input(text, true);
    }
    unsafe fn dispatch(&mut self, s: &str, announce: bool) {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return;
        }
        self.cancel_execution();
        // Keep execution in the compact voice surface. Details are available
        // only when the user expands the panel; submitting text must not
        // implicitly open the transcript.
        // A spoken sentence may arrive in two pieces. Join the second piece to
        // the previous turn when the result is still one clear desktop request.
        let combined = self.last_utterance.as_ref().and_then(|(prev, at)| {
            (at.elapsed().as_secs() < 40 && crate::navigation::continues(prev, trimmed))
                .then(|| format!("{prev}{trimmed}"))
        });
        let usable = combined.filter(|text| {
            !matches!(
                crate::navigation::route(text),
                crate::navigation::Route::Other
            ) || crate::research::digest_intent(text).is_some()
                || crate::agent::wants_action(text)
        });
        self.last_utterance = Some((
            usable.clone().unwrap_or_else(|| trimmed.to_owned()),
            Instant::now(),
        ));
        self.last_input = Instant::now();
        self.start = self.last_input;
        if announce {
            self.add("你", trimmed);
        }
        let spoken = usable.as_deref().unwrap_or(trimmed);
        let (goal, plan) = if let Some(g) = ["任务：", "任务:", "任务 "]
            .iter()
            .find_map(|k| spoken.strip_prefix(k))
        {
            (g.trim_start_matches([' ', ':', '：']), true)
        } else {
            (spoken, false)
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
        if !self.demo.active && goal.trim_end_matches(['。', '！']) == "重新规划" {
            if let Some(name) = self.unmatched_app.take() {
                return self.retry_open(name);
            }
            return self.local_answer("没有待重新规划的应用启动请求。");
        }
        if !self.demo.active
            && matches!(
                goal.trim_end_matches('。'),
                "电脑权限" | "权限设置" | "打开电脑权限" | "开启电脑控制"
            )
        {
            return self.show_access(None);
        }
        if !self.demo.active {
            if let Some(count) = tracking::requested(goal) {
                return tracking::start(self, goal, count);
            }
            match goal.trim_end_matches(['。', '！']) {
                "开启屏幕感知" | "打开屏幕感知" => {
                    if self.capture.is_requested() {
                        return set(self.status, "屏幕感知已开启或正在启动");
                    }
                    return self.handle(5);
                }
                "关闭屏幕感知" | "停止屏幕感知" => {
                    if !self.capture.is_requested() {
                        return set(self.status, "屏幕感知已关闭");
                    }
                    return self.handle(5);
                }
                _ => {}
            }
            for prefix in ["看屏操作", "看屏协作", "看图操作", "看屏执行", "帮我看屏"]
            {
                if let Some(task) = goal.strip_prefix(prefix) {
                    return self.offer_assist(
                        task.trim_start_matches([' ', ':', '：', '，', ',']),
                        prefix == "看图操作",
                    );
                }
            }
        }
        if let Some(plan) = self.previous_search_export_plan(goal) {
            return self.start_user_plan(goal, plan);
        }
        if !self.demo.active
            && (crate::calculator::requested(goal).is_some()
                || self
                    .last_calculation
                    .as_ref()
                    .is_some_and(|value| crate::calculator::continuation(goal, value).is_some()))
        {
            return self.start_agent(goal);
        }
        if !self.demo.active
            && let Some(key) = controls::pilot::shortcut(goal)
        {
            return self.literal(crate::task::Op::Shortcut, key);
        }
        if !self.demo.active
            && (crate::research::conversion_tool(goal).is_some() || crate::presentation::requested(goal) || crate::research::needs_planning(goal))
        {
            return self.start_agent(goal);
        }
        if !self.demo.active && crate::document::requested(goal) {
            return self.new_document(goal);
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
                || ["等待", "勾选", "取消勾选", "向下滚动", "向上滚动", "滚动"]
                    .iter()
                    .any(|k| goal.starts_with(k)) =>
            {
                self.desktop(goal, plan)
            }
            // Everything else is free-form: hand the whole request to the
            // tool-calling agent loop and let the model choose tools or reply.
            _ => {
                if crate::agent::asks_result(goal) {
                    let answer = self
                        .last_action
                        .as_deref()
                        .unwrap_or("当前对话还没有可核实的桌面任务结果。")
                        .to_owned();
                    return self.local_answer(&answer);
                }
                if let Some(answer) = crate::agent::introduction(goal) {
                    return self.local_answer(answer);
                }
                self.start_agent(goal)
            }
        }
    }
    // Attach usage, model and elapsed time to the answer that just finished
    // and refresh the session summary line.
    unsafe fn finish_turn(&mut self) {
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
    unsafe fn run_tasks(&mut self, out: &std::path::Path, tasks: &[String]) {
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
            if self.job.is_some()
                || self.switching.is_some()
                || self.conversation.session.busy
                || self.session.busy
            {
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
    unsafe fn local_answer(&mut self, answer: &str) {
        self.last_utterance = None;
        self.last_turn_was_conversation = false;
        self.show_answer(answer);
        let secs = self.start.elapsed().as_secs_f64();
        let model = self.profile.model.clone();
        self.transcript.borrow_mut().finish_local(&model, secs);
        self.remember_item(Item::Usage(model, 0, 0, secs));
    }
    unsafe fn show_answer(&mut self, answer: &str) {
        self.show_labeled_answer("WaLi", answer);
    }
    unsafe fn show_labeled_answer(&mut self, label: &str, answer: &str) {
        self.add(label, answer);
        self.last_reply = Some(answer.to_string());
        if self.settings.speak_enabled {
            self.feed_reply(answer, true)
        }
        set(self.status, "已回答 · 可以继续追问");
        self.doubao_complete_tool();
    }
    unsafe fn toggle_activity(&mut self, tag: isize) {
        if tag >= 0 {
            self.transcript.borrow_mut().toggle(tag as usize);
        }
    }
    unsafe fn copy_answer(&mut self, tag: isize) {
        if tag >= 0 {
            self.transcript.borrow_mut().copy_answer(tag as usize);
        }
    }
    unsafe fn reset_copy(&mut self, tag: isize) {
        if tag >= 0 {
            self.transcript.borrow_mut().reset_copy(tag as usize);
        }
    }
    unsafe fn handle(&mut self, tag: isize) {
        match tag {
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
                self.stop();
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
                if let Some(v) = &self.voice
                    && self.utterance.is_none()
                    && text(self.entry).is_empty()
                {
                    v.finish_draft();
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
                            set(self.status, "未配置豆包 API Key · 改用本地听写");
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
            6..=8 | 18..=25 | 40..=49 | settings::OPEN_DOUBAO_ACTIVATION | 100..=103 => {
                self.configure(tag)
            }
            9 | 50..=75 => {
                if let Err(e) = self.history_action(tag) {
                    self.history_error(&e)
                }
            }
            10 => {
                if self.approval_pending() {
                    self.resume()
                } else {
                    set(self.status, "当前没有等待确认的操作");
                }
            }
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
                    if let navigation::Resource::Document(path)
                    | navigation::Resource::Workbook(path) = &resource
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
                    if let Err(e) = self.switch(
                        &name,
                        launch,
                        baidu_query.as_deref(),
                        token,
                        lease,
                        reply.clone(),
                    ) {
                        let _ = reply.send(Err(e.into()));
                    }
                }
                Event::Practice(r) => self.demo.respond(r),
                Event::Plan(id, result) if id == self.session.revision => match result {
                    Ok(p) => self.review_plan(p),
                    Err(e) => self.complete(Err(e)),
                },
                Event::AgentLog(id, kind, detail)
                    if id == self.session.revision && self.job.is_some() =>
                {
                    if kind == "智能体 · 调用"
                        && let Some(query) = crate::research::logged_query(&detail)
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
                    } else { Err("已取消或任务已改变，未保存旧任务检查点".into()) };
                    let _ = reply.send(result);
                }
                Event::DoubaoRoute(turn, revision, result) => self.voice_route_decision(turn, revision, result),
                Event::InputDecision(generation, task, input, result) => self.input_decision(generation, task, input, result),
                Event::ConversationDelta(id, delta) => self.conversation_delta(id, &delta),
                Event::ConversationReply(id, result) => self.finish_conversation(id, result),
                Event::Notice(id, n) if id == self.session.revision => self.notice(n),
                Event::ScopedNotice(id, token, n)
                    if id == self.session.revision && token.check().is_ok() =>
                {
                    self.notice(n)
                }
                Event::VerifiedCalculation(id, token, value)
                    if id == self.session.revision && token.accepts_verified_result() =>
                {
                    if let Some(job) = self.job.as_mut() {
                        job.verified_calculation = Some(value);
                    }
                }
                Event::AgentCapture(id, token, reply)
                    if id == self.session.revision && token.check().is_ok() =>
                {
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
                        self.fragment("WaLi\n", true);
                        self.streaming = true;
                        self.transcript.borrow_mut().begin_assistant();
                        set(
                            self.status,
                            &format!(
                                "正在生成 · 首段 {} ms · 可随时停止",
                                self.start.elapsed().as_millis()
                            ),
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
                Event::Hot => {
                    let _: () = msg_send![self.w,makeKeyAndOrderFront:NIL];
                    let app: Obj = msg_send![class!(NSApplication), sharedApplication];
                    let _: () = msg_send![app,activateIgnoringOtherApps:Bool::YES];
                }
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
                            set(self.status, "未配置豆包 API Key · 改用本地听写");
                        }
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
                }
                Event::Auth(id, false) if id == self.mic => {
                    self.speech_failure("请在隐私与安全性中允许麦克风");
                    self.show_access(Some(permissions::Pending::Mic))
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
                    let desktop_task =
                        self.mic_on && (self.job.is_some() || self.suspended.is_some());
                    if desktop_task && !done {
                        continue;
                    }
                    if self.mic_on
                        && !desktop_task
                        && self.attention.awaiting_invocation()
                        && crate::attention::invocation(&s).is_none()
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
                    if crate::intent::is_ignorable(&s) {
                        if done {
                            let status = if self.job.is_some()
                                || self.suspended.is_some()
                                || self.session.busy
                            {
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
                            || self
                                .echo_tail
                                .is_some_and(|t| t.elapsed().as_millis() < 900))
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
                            && crate::attention::invocation(&s).is_none()
                        {
                            continue;
                        }
                        if done && self.voice.as_ref().is_some_and(|v| v.processed) {
                            self.attention.end_utterance();
                        }
                        let speech = if desktop_task {
                            crate::attention::hear_during_task(&s, done)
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
                            crate::attention::Speech::Ignore => {
                                if done {
                                    self.resume_mic();
                                }
                                continue;
                            }
                            command @ (crate::attention::Speech::Wake
                            | crate::attention::Speech::Silence) => {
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
                                            crate::attention::Speech::Wake => {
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
                            crate::attention::Speech::Text(text) => text,
                        }
                    } else {
                        s
                    };
                    // Two parallel paths: live dialogue (listen, recognize,
                    // speak) never cancels a background task. The committed
                    // utterance goes through the duplex seam: an active reply
                    // pauses at once, anything else enters the work queue.
                    if self.conversation.session.busy {
                        self.cancel_conversation();
                    }
                    let utterance = self.duplex.open(&s);
                    if self.duplex.admit(&utterance, false) == crate::realtime::Decision::PauseReply
                    {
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
                                self.remember_item(Item::Line("WaLi".into(), s.clone()));
                                self.last_reply = Some(s.clone());
                            } else {
                                self.add("WaLi", &s);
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
            self.final_utterance
                || self.voice.as_ref().is_some_and(|v| {
                    voice::draft_timed_out(v.offline(), draft.changed.elapsed().as_millis())
                })
        }) {
            self.commit_transcript();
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
        self.track_position();
        self.advance_queue();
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
static CLI_ARGS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

// Effective command line for this process: real argv, or the arguments an
// automated caller delivered through the LaunchServices request file. Any
// mode check must ask here rather than std::env::args().
pub(crate) fn cli_args() -> &'static [String] {
    CLI_ARGS.get().map(Vec::as_slice).unwrap_or(&[])
}

pub(crate) fn launch_args() -> Vec<String> {
    // LaunchServices may prepend -psn_0_* when an app bundle is opened from
    // Finder/open; it is not a user argument.
    std::env::args()
        .filter(|a| !a.starts_with("-psn_"))
        .collect()
}

// A request launched through LaunchServices has no terminal attached; send
// both streams to the file the caller asked for so output stays observable.
fn redirect_output(path: &str) {
    unsafe extern "C" {
        fn dup2(old: i32, new: i32) -> i32;
    }
    use std::os::fd::AsRawFd;
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
    else {
        return;
    };
    unsafe {
        dup2(file.as_raw_fd(), 1);
        dup2(file.as_raw_fd(), 2);
    }
}

pub fn run() {
    install_panic_hook();
    unsafe {
        objc2::rc::autoreleasepool(|_| {
            let mut cli = launch_args();
            if cli.len() == 1 {
                if let Some(request) = launch_request::take() {
                    for (key, value) in &request.env {
                        std::env::set_var(key, value);
                    }
                    if let Some(path) = &request.stdout {
                        redirect_output(path);
                    }
                    cli.extend(request.args);
                }
            }
            let _ = CLI_ARGS.set(cli.clone());
            let arg = |i: usize| cli.get(i).map(String::as_str);
            if cli.iter().any(|s| s == "--check-permissions") {
                let report = format!(
                    "ax_trusted={} ax_usable={} post_events={} pid={}",
                    controls::trusted(),
                    controls::usable(),
                    controls::event_access(),
                    std::process::id()
                );
                // Find the output path after the flag: LaunchServices can
                // insert its own arguments, so positions are not guaranteed.
                let target = cli
                    .iter()
                    .position(|s| s == "--check-permissions")
                    .and_then(|i| cli.get(i + 1));
                if let Some(path) = target {
                    std::fs::write(path, &report).expect("无法写入权限诊断结果");
                } else {
                    println!("{report}");
                }
                return;
            }
            if cli.iter().any(|s| s == "--show-data-flows") {
                println!("{}", crate::dataflow::text_summary());
                println!(
                    "{}",
                    crate::dataflow::inventory_text(&crate::dataflow::support_dir())
                );
                return;
            }
            if arg(1) == Some("--check-presentation") {
                let root = navigation::test_dir();
                std::fs::create_dir(&root).expect("无法创建演示文稿验证目录");
                return crate::presentation::check(&root).expect("演示文稿写入核验失败");
            }
            if arg(1) == Some("--check-excel-edit") {
                let root = navigation::test_dir();
                std::fs::create_dir_all(&root).expect("无法创建表格编辑验证目录");
                return crate::workbook_edit::check(&root).expect("已有工作簿编辑核验失败");
            }
            if arg(1) == Some("--check-excel-cells") {
                let root = navigation::test_dir().join("excel-cells");
                std::fs::create_dir_all(&root).expect("无法创建 Excel 验证目录");
                crate::workbook_edit::check_cells(&root).expect("Excel 单元格编辑核验失败");
                return;
            }
            if arg(1) == Some("--check-word-document") {
                let root = navigation::test_dir().join("word-document");
                std::fs::create_dir_all(&root).expect("无法创建 Word 验证目录");
                crate::word::check(&root).expect("Word 文档创建核验失败");
                return;
            }
            if arg(1) == Some("--check-window-binding") {
                let fixture = cli.get(2).cloned().unwrap_or_default();
                if let Err(error) = workflow::check_window_binding(&fixture) {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
                return;
            }
            if arg(1) == Some("--check-office-window-binding") {
                if let Err(error) = workflow::check_office_window_binding() {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
                return;
            }
            if arg(1) == Some("--ax-dump") {
                let pid: i32 = cli.get(2).expect("pid").parse().expect("pid");
                let limit: usize = cli.get(3).and_then(|s| s.parse().ok()).unwrap_or(3000);
                let needle = cli.get(4).cloned().unwrap_or_default();
                let out = cli.get(5).cloned();
                return controls::dump_tree(pid, limit, &needle, out.as_deref());
            }
            if arg(1) == Some("--input-check") {
                return voice::input::diagnostic();
            }
            if arg(1) == Some("--speech-transcribe") {
                return voice::check_command(cli.get(2).expect("48 kHz mono f32le"), None);
            }
            if arg(1) == Some("--speech-command-check") {
                let path = cli.get(2).expect("48 kHz mono f32le");
                let expected = cli.get(3).expect("预期中文指令");
                return voice::check_command(path, Some(expected));
            }
            if arg(1) == Some("--vad-check") {
                return voice::vad::check(cli.get(2).expect("48 kHz mono f32le"), true);
            }
            if arg(1) == Some("--vad-silence") {
                return voice::vad::check(cli.get(2).expect("48 kHz mono f32le"), false);
            }
            if arg(1) == Some("--tts-check") {
                let text = cli.get(2).expect("合成文本");
                let out = cli.get(3).expect("输出 wav 路径");
                return voice::tts::check(text, out);
            }
            if arg(1) == Some("--check-reading-flow") {
                return voice::check_reading();
            }
            if arg(1) == Some("--check-doubao") {
                let key = cli.get(2).map(String::as_str).unwrap_or("");
                let wav = cli.get(3).map(String::as_str);
                crate::realtime::doubao::diagnostic(key, wav);
                return;
            }
            if cli.iter().any(|s| s == "--vision-bench") {
                return vision_bench::bench();
            }
            let app: Obj = msg_send![class!(NSApplication), sharedApplication];
            let _: Bool = msg_send![app,setActivationPolicy:0isize];
            menus(app);
            video::register();
            let mut a = ui::build();
            events::idle_pump();
            if arg(1) == Some("--check-duplex") {
                return a.check_duplex();
            }
            if arg(1) == Some("--check-voice-continuation") {
                return a.check_voice_continuation();
            }
            if arg(1) == Some("--check-task-presentation") {
                return a.check_task_presentation();
            }
            if matches!(arg(1), Some("--check-screen-read" | "--check-browser-excel" | "--check-browser-ppt")) {
                return workflow::check_ui_loop(&mut a, cli.get(2).cloned(), false);
            }
            if arg(1) == Some("--check-vision-targets") {
                let fixture = cli.get(2).cloned().unwrap_or_default();
                let mode = cli.get(3).cloned().unwrap_or_else(|| "standard".into());
                workflow::check_vision_targets(&fixture, &mode);
                return;
            }
            if arg(1) == Some("--check-browser-sources") {
                return workflow::check_browser_sources(&mut a, cli.get(2).cloned());
            }
            if arg(1) == Some("--check-realtime-voice") {
                let script = cli
                    .get(2)
                    .cloned()
                    .unwrap_or_else(|| "scripts/realtime_gateway.py".into());
                workflow::check_realtime_voice(&script);
                return;
            }
            if arg(1) == Some("--check-guidance") {
                let fixture = cli.get(2).cloned().unwrap_or_default();
                workflow::check_guidance(&mut a, &fixture);
                return;
            }
            if arg(1) == Some("--check-chinese-adaptation") {
                let fixture = cli.get(2).cloned().unwrap_or_default();
                let output = cli.get(3).cloned();
                workflow::check_chinese_adaptation(&mut a, &fixture, output.as_deref());
                return;
            }
            if arg(1) == Some("--check-dataflow") {
                let workdir = cli.get(2).cloned().unwrap_or_default();
                workflow::check_dataflow(&mut a, &workdir);
                return;
            }
            if arg(1) == Some("--check-focus-observation") {
                let fixture = cli.get(2).expect("需要本地测试页面地址");
                return workflow::check_ui_loop(&mut a, Some(fixture.clone()), true);
            }
            if matches!(arg(1), Some("--check-ui-loop" | "--check-ppt-delivery")) {
                return workflow::check_ui_loop(&mut a, None, false);
            }
            if arg(1) == Some("--run") {
                let out = std::path::PathBuf::from(cli.get(2).expect("输出文件路径"));
                let tasks: Vec<String> = cli.iter().skip(3).cloned().collect();
                if tasks.is_empty() {
                    eprintln!("用法: --run 输出文件 任务1 [任务2 ...]");
                    std::process::exit(2);
                }
                return a.run_tasks(&out, &tasks);
            }
            if let Some(
                kind @ ("--check-open-excel"
                | "--check-open-powerpoint"
                | "--check-open-waliapi"
                | "--check-open-chrome"
                | "--check-open-codex"
                | "--check-open-browser"
                | "--check-doubao-desktop"),
            ) = arg(1)
            {
                return navigation::check_open(&mut a, kind);
            }
            if arg(1) == Some("--check-document") || navigation::chart_check() {
                return navigation::check_document(&mut a);
            }
            if arg(1) == Some("--speech-check") {
                return voice::check_fixture(&mut a, cli.get(2).expect("48 kHz mono f32le"));
            }
            if arg(1) == Some("--settings-preview") {
                return a.preview_surfaces(cli.get(2).expect("folder"));
            }
            a.headless = cli.iter().any(|s| s == "--bench" || s == "--smoke");
            if cli.iter().any(|s| s == "--bench") {
                return events::bench(a);
            }
            a.tick();
            if cli.iter().any(|x| x == "--smoke") {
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
                while a.job.is_some() && start.elapsed().as_secs() < 4 {
                    a.tick();
                    let enabled: Bool = msg_send![a.confirm, isEnabled];
                    assert!(!enabled.as_bool(), "actions must never wait for a click");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                assert_eq!(text(a.demo.result), "预览完成");
                assert!(text(a.status).contains("已处理 3 步"));
                println!("3-step practice verified without confirmations");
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
                while a.job.is_some() && start.elapsed().as_secs() < 2 {
                    a.tick();
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                assert_eq!(text(a.demo.result), "预览完成");
                assert!(text(a.status).contains("已处理 1 步"));
                a.stop();
                assert!(a.last_label.is_none());
                println!("follow-up press and isolated practice verified");
                let old = a.session.begin("上一轮".into()).0;
                a.tx.send(Event::Speech(a.mic, vec!["定位 预览".into()], false))
                    .unwrap();
                a.tx.send(Event::Reply(old, Ok("过时回答".into()))).unwrap();
                a.tick();
                // A partial never cancels an in-flight answer; it only previews,
                // and the current reply still finishes.
                assert!(!a.session.busy && a.session.revision == old && a.utterance.is_some());
                a.stop();
                println!("partial speech previews without interrupting the answer");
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
                let speech_id = a.mic;
                a.tx.send(Event::Speech(speech_id, vec!["五".into()], true))
                    .unwrap();
                a.tick();
                assert!(a.job.is_some() && a.utterance.is_none() && text(a.entry).is_empty());
                assert!(!a.session.busy);
                println!("isolated numeric speech leaves the current task running");
                a.moving(8., 0.);
                assert!(a.suspended.is_some() && a.job.is_none());
                a.handle(17);
                assert!(a.suspended.is_none() && a.job.is_some());
                a.stop();
                a.tick();
                assert!(a.job.is_none() && a.suspended.is_none());
                println!("takeover, resume, stop verified");
                a.submit("等待 不存在".into());
                a.tx.send(Event::Speech(a.mic, vec!["嗯".into()], true))
                    .unwrap();
                a.tick();
                assert!(a.job.is_some() && !a.session.busy);
                a.submit("好的".into());
                assert!(a.job.is_some() && a.session.queued() == 0);
                a.submit("然后定位 预览".into());
                assert!(a.job.is_some() && a.session.queued() == 1);
                a.submit("停止".into());
                assert!(a.job.is_none() && a.session.queued() == 0);
                println!("noise ignored and follow-ups queued in order");
                a.demo.active = true;
                set(a.demo.result, "");
                a.submit("取消勾选 自动保存，然后点击 预览".into());
                let start = Instant::now();
                while a.job.is_some() && start.elapsed().as_secs() < 2 {
                    a.tick();
                    let enabled: Bool = msg_send![a.confirm, isEnabled];
                    assert!(!enabled.as_bool());
                    std::thread::sleep(std::time::Duration::from_millis(3));
                }
                let checked: isize = msg_send![a.demo.check, state];
                assert_eq!(checked, 0);
                assert_eq!(text(a.demo.result), "预览完成");
                a.stop();
                a.demo.active = false;
                println!("unchecked practice executed straight through");
                a.demo.active = false;
                a.handle(6);
                a.add("测试", "初始化");
                a.stop();
                a.tick();
                a.clear_log();
                a.add("你", "搜索并整理到桌面 md");
                a.begin_job();
                a.job.as_mut().unwrap().agent = true;
                a.add("智能体 · 调用", r#"web_search {"query":"示例"}"#);
                let revision = a.session.revision;
                a.moving(8., 0.);
                a.passive_input("检测到滚轮操作");
                assert!(a.job.is_some() && a.session.revision == revision);
                a.takeover("检测到键盘输入");
                assert!(a.job.is_none() && a.session.revision != revision);
                assert!(text(a.status).contains("检测到键盘输入"));
                a.transcript.borrow().check_interrupted();
                println!(
                    "background search ignores motion and scroll, explicit takeover leaves no completed step"
                );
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
                if controls::own_event(e) {
                    return;
                }
                let kind: usize = msg_send![e, type];
                dispatch(|a| {
                    if kind == 5 {
                        if a.job.is_some() {
                            let dx: f64 = msg_send![e, deltaX];
                            let dy: f64 = msg_send![e, deltaY];
                            a.moving(dx, dy)
                        }
                    } else if kind == 22 {
                        a.passive_input("检测到滚轮操作")
                    } else {
                        a.passive_input("检测到鼠标按下或拖动")
                    }
                });
            });
            let mask: usize =
                (1 << 1) | (1 << 3) | (1 << 5) | (1 << 6) | (1 << 7) | (1 << 22) | (1 << 25);
            let _: Obj = msg_send![class!(NSEvent),addGlobalMonitorForEventsMatchingMask:mask,handler:&*mouse];
            let global = RcBlock::new(move |e: Obj| {
                if controls::own_event(e) {
                    return;
                }
                let code: u16 = msg_send![e, keyCode];
                let flags: usize = msg_send![e, modifierFlags];
                if code != 49 || flags & 0x60000 != 0x60000 {
                    dispatch(|a| a.passive_input("检测到键盘输入"));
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
                        if a.archive.visible {
                            a.handle(51);
                            return;
                        }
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
                // Key events delivered to WaLi's own window belong to its
                // input box and controls. Typing or sending a follow-up here
                // must never be mistaken for taking over another app.
                e
            });
            let _: Obj = msg_send![class!(NSEvent),addLocalMonitorForEventsMatchingMask:1024usize,handler:&*local];
            let _: () = msg_send![w,makeKeyAndOrderFront:NIL];
            let _: () = msg_send![app,activateIgnoringOtherApps:Bool::YES];
            let _: () = msg_send![app, run];
        })
    }
}

#[cfg(test)]
mod front_owner_tests {
    use super::*;

    const REGULAR_A: FrontOwner = FrontOwner {
        pid: 101,
        policy: 0,
    };
    const REGULAR_B: FrontOwner = FrontOwner {
        pid: 202,
        policy: 0,
    };
    const ACCESSORY: FrontOwner = FrontOwner {
        pid: 303,
        policy: 1,
    };

    #[test]
    fn regular_frontmost_app_wins() {
        let owners = FrontOwners {
            frontmost: Some(REGULAR_A),
            menu_bar: Some(REGULAR_B),
        };
        assert_eq!(owners.resolved(), Some(REGULAR_A));
    }

    #[test]
    fn accessory_frontmost_does_not_shadow_regular_menu_bar_owner() {
        let owners = FrontOwners {
            frontmost: Some(ACCESSORY),
            menu_bar: Some(REGULAR_B),
        };
        assert_eq!(owners.resolved(), Some(REGULAR_B));
        assert_eq!(owners.resolved_pid(), REGULAR_B.pid);
    }

    #[test]
    fn accessory_frontmost_falls_back_when_menu_bar_owner_is_not_regular() {
        let owners = FrontOwners {
            frontmost: Some(ACCESSORY),
            menu_bar: None,
        };
        assert_eq!(owners.resolved(), Some(ACCESSORY));
        let owners = FrontOwners {
            frontmost: Some(ACCESSORY),
            menu_bar: Some(FrontOwner {
                pid: 404,
                policy: 2,
            }),
        };
        assert_eq!(owners.resolved(), Some(ACCESSORY));
    }

    #[test]
    fn accessory_frontmost_with_another_regular_owner_does_not_claim_target() {
        let owners = FrontOwners {
            frontmost: Some(ACCESSORY),
            menu_bar: Some(REGULAR_B),
        };
        assert_ne!(owners.resolved_pid(), REGULAR_A.pid);
    }

    #[test]
    fn wali_self_on_front_keeps_regular_frontmost_semantics() {
        let wali = FrontOwner {
            pid: std::process::id() as i32,
            policy: 0,
        };
        let owners = FrontOwners {
            frontmost: Some(wali),
            menu_bar: Some(REGULAR_A),
        };
        assert_eq!(owners.resolved(), Some(wali));
    }

    #[test]
    fn no_frontmost_app_uses_regular_menu_bar_owner() {
        let owners = FrontOwners {
            frontmost: None,
            menu_bar: Some(REGULAR_A),
        };
        assert_eq!(owners.resolved(), Some(REGULAR_A));
    }
}
