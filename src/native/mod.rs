// [INPUT]: AppKit与主线程事件。
// [OUTPUT]: 定义App状态、事件和原生框架绑定。
// [POS]: 主线程状态中心，供 startup 和 tick 使用。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

#![allow(unsafe_op_in_unsafe_fn)]
use crate::{
    conversation::session::{Local, Session, classify},
    services::connection::Profile,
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
use crate::conversation::history::Item;
mod controls;
mod conversation;
mod doubao_voice;
mod events;
mod guided;
mod input_router;
mod launch_request;
mod navigation;
mod permissions;
mod player;
use events::UiSender;
mod practice;
mod task_menu;
mod terminal;
mod tracking;
mod video;
mod vision_bench;
mod voice;
mod wallpaper;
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
        crate::desktop::coordinator::ActionLease,
        navigation::Reply,
    ),
    Switch(
        u64,
        crate::task::Cancel,
        String,
        bool,
        Option<String>,
        crate::desktop::coordinator::ActionLease,
        navigation::Reply,
    ),
    Practice(practice::Request),
    Test(u64, Result<String, String>),
    Models(u64, Result<Vec<String>, String>),
    Video(u64, video::CaptureToken, Result<usize, &'static str>),
    Speech(u64, Vec<String>, bool),
    Doubao(u64, crate::realtime::doubao::VoiceEvent),
    Auth(u64, bool),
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
    Phase(crate::task::Cancel, &'static str),
    AgentCapture(u64, crate::task::Cancel, navigation::Reply),
    Usage(u64, u64, u64),
    DoubaoRoute(u64, u64, Result<doubao_voice::VoiceRoute, String>),
    InputDecision(
        u64,
        Option<crate::desktop::coordinator::TaskId>,
        String,
        Result<input_router::Decision, String>,
    ),
    ConversationDelta(u64, String),
    ConversationReply(u64, Result<(String, crate::services::model::Usage), String>),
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
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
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
    playback: crate::conversation::dialogue::Playback,
    duplex: crate::realtime::Duplex,
    restart_after_read: bool,
    echo_tail: Option<Instant>,
    final_utterance: bool,
    start: Instant,
    refreshed: Option<Instant>,
    job: Option<workflow::Job>,
    run_channel: Option<RunChannel>,
    switching: Option<navigation::Switch>,
    suspended: Option<(i32, crate::desktop::resume::Suspended)>,
    // Agent snapshot kept while a resume waits for a permission grant.
    resume_carry: Option<(i32, crate::desktop::resume::AgentState)>,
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
    guided: Option<guided::Guided>,
    player: Option<player::Player>,
    tray: Obj,
    input_router: input_router::Router,
    voice_timing: Option<crate::diagnostics::performance::Span>,
    task_activity: String,
    phase: Option<(&'static str, Instant)>,
    attention: crate::conversation::attention::Attention,
    attention_clock: Instant,
    guidance: crate::conversation::guidance::Session,
    history_delete_pending: bool,
}
unsafe extern "C-unwind" fn action(_: &AnyObject, _: Sel, sender: Obj) {
    let tag: isize = msg_send![sender, tag];
    if tag == 800 {
        return task_menu::popup(sender);
    }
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
        let text = format!("[oriwake-panic] {message} @ {location}");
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
        let font: Obj =
            msg_send![class!(NSFont),systemFontOfSize:if heading{13f64}else{15f64},weight:if heading{0.4f64}else{0f64}];
        let color: Obj = if heading {
            if msg.starts_with("Oriwake") {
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
        self.playback = crate::conversation::dialogue::Playback::default();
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
        if self.video.as_ref().is_some_and(|stream| stream.token() == token) {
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
        self.session.queue_held = self.session.has_queued();
        self.interrupt_playback();
        self.cancel_request();
        if !self.mic_on {
            self.stop_all_capture();
            return set(
                self.status,
                if self.session.queue_held {
                    "已取消当前任务 · 队列暂停"
                } else {
                    "已停止 · 保留本次对话"
                },
            );
        }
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
}

mod actions;
mod requests;
mod startup;
mod tick;
pub use startup::run;
pub(crate) use startup::{cli_args, launch_args};

#[cfg(test)]
mod front_owner_tests {
    use super::*;

    const REGULAR_A: FrontOwner = FrontOwner { pid: 101, policy: 0 };
    const REGULAR_B: FrontOwner = FrontOwner { pid: 202, policy: 0 };
    const ACCESSORY: FrontOwner = FrontOwner { pid: 303, policy: 1 };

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
            menu_bar: Some(FrontOwner { pid: 404, policy: 2 }),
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
