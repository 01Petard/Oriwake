// [INPUT]: 主线程事件与模型工具协议。
// [OUTPUT]: 维护Job、ProfileBrain和AgentBridge。
// [POS]: 连接 harness 与 AppKit 事件队列。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Main-thread presenter for the desktop runner. The AX worker only sees immutable steps.
use super::*;
use crate::desktop::coordinator::ActionOutcome;
use crate::desktop::resume::{AgentProgress, AgentState, Suspended};
use crate::task::{self, ActionGuard, Bounds, Cancel, Notice, Op, Plan};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use crate::harness::Tools;
use serde_json::json;
pub struct Job {
    pub pid: i32,
    pub(super) task_id: crate::desktop::coordinator::TaskId,
    pub(super) cancel: Cancel,
    plan: Option<Plan>,
    pub goal: Option<String>,
    fallback: Option<String>,
    planner_goal: Option<String>,
    pub agent: bool,
    inbox: Option<Sender<String>>,
    desktop_active: Arc<AtomicBool>,
    pub(super) verified_calculation: Option<String>,
    /// Snapshot source for pausing and resuming this turn.
    progress: Arc<AgentProgress>,
}
impl Job {
    pub(super) fn supplement(&self, text: &str) -> bool {
        self.agent
            && self
                .inbox
                .as_ref()
                .is_some_and(|tx| self.cancel.publish_revision(tx, text.to_owned()))
    }
    fn passive_takeover(&self) -> bool {
        !self.agent || self.desktop_active.load(Ordering::Acquire)
    }
}
#[test]
fn background_research_does_not_claim_the_mouse() {
    let mut job = Job {
        pid: 1,
        task_id: crate::desktop::coordinator::TaskId::next(),
        cancel: Cancel::default(),
        plan: None,
        goal: None,
        fallback: None,
        planner_goal: None,
        agent: true,
        inbox: None,
        desktop_active: Arc::default(),
        verified_calculation: None,
        progress: Arc::default(),
    };
    assert!(!job.passive_takeover());
    for tool in [
        "web_search",
        "read_page",
        "find_apps",
        "browser_search",
        "ui_click",
        "screen_task",
        "write_desktop_file",
    ] {
        job.desktop_active.store(controls_desktop(tool), Ordering::Release);
        assert_eq!(
            job.passive_takeover(),
            !matches!(tool, "web_search" | "read_page" | "find_apps")
        );
    }
    job.agent = false;
    job.desktop_active.store(false, Ordering::Release);
    assert!(job.passive_takeover());
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.stop()
    }
}
struct ProfileBrain {
    task_id: crate::desktop::coordinator::TaskId,
    prefer_stream: bool,
    cancel: Cancel,
    profile: crate::services::connection::Profile,
    usage: std::sync::Arc<std::sync::Mutex<crate::services::model::Usage>>,
}
impl crate::harness::Brain for ProfileBrain {
    fn turn(
        &mut self,
        messages: &[serde_json::Value],
        tools: &serde_json::Value,
    ) -> Result<crate::harness::Turn, String> {
        let cancel = self.cancel.clone();
        self.turn_scoped(messages, tools, &cancel)
    }
    fn turn_scoped(
        &mut self,
        messages: &[serde_json::Value],
        tools: &serde_json::Value,
        cancel: &Cancel,
    ) -> Result<crate::harness::Turn, String> {
        let profile = self.profile.clone();
        let messages = messages.to_vec();
        let tools = tools.clone();
        let prefer_stream = self.prefer_stream;
        let task_id = self.task_id;
        let (turn, usage, streaming) = crate::services::model::cancellable(cancel, async move {
            profile
                .agent_turn(&messages, &tools, prefer_stream, task_id.get())
                .await
        })?;
        self.prefer_stream = streaming;
        if let Ok(mut total) = self.usage.lock() {
            total.prompt += usage.prompt;
            total.completion += usage.completion;
        }
        Ok(turn)
    }
    fn wrap_up(&mut self, goal: &str, notes: &str) -> Result<String, String> {
        let cancel = self.cancel.clone();
        self.wrap_up_scoped(goal, notes, &cancel)
    }
    fn wrap_up_scoped(&mut self, goal: &str, notes: &str, cancel: &Cancel) -> Result<String, String> {
        let profile = self.profile.clone();
        let question = format!("用户请求：{goal}\n\n已有执行记录：\n{notes}");
        let (text, usage) = crate::services::model::cancellable(cancel, async move {
            profile.answer(
            "你是 Oriwake。工具步数已用完，请只根据下面已经获得的执行记录，用中文直接回答用户：先给已确认的结论和来源，再简要说明尚未核实或未完成的部分；不要编造记录中没有的数据，不要提及内部步数限制。",
            &question,
        ).await
        })?;
        if let Ok(mut total) = self.usage.lock() {
            total.prompt += usage.prompt;
            total.completion += usage.completion;
        }
        Ok(text)
    }
}

// Bridges agent tool calls to the main thread. Launches and file opens reuse
// the same verified Resource/Switch requests as the deterministic runner.
struct AgentBridge {
    usage: std::sync::Arc<std::sync::Mutex<crate::services::model::Usage>>,
    revision: u64,
    pending: bool,
    view: Option<controls::observe::View>,
    focus_watch: Option<controls::focus::Watch>,
    model_observation: Option<crate::desktop::coordinator::ObservationPermit>,
    open_presentation: bool,
    has_model_turn: bool,
    // True once this task has held an action-ready observation. The guard's
    // no-view branch uses it to tell the common post-action invalidation (the
    // planner already received a fresh 窗口观察 in the previous tool result)
    // apart from a planner that has never seen the target window.
    ever_action_ready: bool,
    desktop_active: Arc<AtomicBool>,
    tx: UiSender,
    id: u64,
    task_id: crate::desktop::coordinator::TaskId,
    cancel: Cancel,
    pid: i32,
    screen: NSSize,
    screen_lock_probe: fn() -> bool,
    profile: Profile,
    // Circuit breaker (Skydive-style): the same failed action must never
    // loop. Keyed by tool + argument digest, cleared on success.
    failures: std::collections::HashMap<String, u32>,
    screen_tasks: u32,
    screen_reads: u32,
    scroll_after: Option<video::FrameMark>,
    last_screen: Option<controls::pilot::WindowRead>,
    prefetch: Option<controls::pilot::WindowPrefetch>,
    stagnant_scroll: Option<i32>,
    last_type_verified: bool,
    last_call_dispatched: bool,
    last_plan_verified: bool,
    last_action_receipt: Option<crate::native::video::ActionReceipt>,
    // Once a protected field or unknown draft is rejected, every write route
    // stays closed for the rest of this task. Store only a fixed category,
    // never field text or any user draft.
    write_protection: Option<&'static str>,
    // Read by the main thread when the task is paused, so a later「继续」can
    // check what was verified and what still needs a readback.
    progress: Arc<AgentProgress>,
    // Set when a resumed turn still owes a read-only check for an action
    // submitted before the pause. Until that check succeeds, any tool that
    // could write is refused, so resuming can never submit the action twice.
    resume_guard: bool,
    // One high-impact action the user explicitly confirmed. Consumed by the
    // exact call it matches, never reused for a later one.
    approved: Option<crate::desktop::approval::Request>,
    // Text pasted with `type_text` that has not been submitted yet.
    draft: Option<String>,
    // The latest observation showed a decision dialog on screen.
    risk_dialog: bool,
    // Window the last successful step worked in, and whether a window change
    // still needs a fresh observation before the next write may proceed.
    binding: Option<crate::desktop::binding::Binding>,
    needs_rebind: bool,
}

// Tools that only look and read. A resumed turn with an unverified action may
// use these first; anything else could mutate the desktop a second time.
fn read_only_observation(name: &str) -> bool {
    matches!(
        name,
        "ui_inspect"
            | "ui_find"
            | "ui_wait"
            | "screen_read"
            | "screen_task"
            | "ui_scroll"
            | "list_windows"
            | "read_file"
            | "list_folder"
            | "find_files"
            | "find_apps"
            | "web_search"
            | "read_page"
            | "browser_search"
    )
}

// A successful read-only observation discharges the guard: the owed check
// was made against the live desktop. A failed one keeps the guard, so the
// turn still cannot submit the paused action again.
fn resume_guard_discharged(guard: bool, name: &str, succeeded: bool) -> bool {
    guard && succeeded && name != "find_apps" && read_only_observation(name)
}

// Decide whether this call may proceed without asking the user. A confirmed
// request is consumed by the single matching call; every other high-impact
// call yields the request that must be confirmed first.
fn approval_decision(
    approved: &mut Option<crate::desktop::approval::Request>,
    name: &str,
    args: &serde_json::Value,
    context: &crate::desktop::approval::Context<'_>,
) -> Result<(), crate::desktop::approval::Request> {
    let Some(request) = crate::desktop::approval::classify(name, args, context) else {
        return Ok(());
    };
    if approved.as_ref().is_some_and(|granted| granted.matches(name, args)) {
        *approved = None;
        return Ok(());
    }
    Err(request)
}

mod preflight;
pub(crate) use preflight::BROWSER_SEARCH_READ_MARKER;
use preflight::*;
mod activity;
mod launch;
mod lifecycle;
mod presentation_checks;
pub(super) use activity::*;
mod bridge;
mod dispatch;
mod execute;
mod readback;
mod tools;
mod ui_check;
pub(super) use ui_check::*;
mod browser_check;
pub(super) use browser_check::*;
mod vision_check;
pub(super) use vision_check::*;
mod realtime_check;
pub(super) use realtime_check::*;
mod guidance;
pub(super) use guidance::*;
mod adaptation_check;
pub(super) use adaptation_check::*;
mod window_check;
pub(super) use window_check::*;
mod privacy;
pub(super) use privacy::*;
#[cfg(test)]
mod reliability_tests;
