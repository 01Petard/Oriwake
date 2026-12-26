//! Pausing a task and picking it up again.
//!
//! A fixed plan can hand its remaining steps back to the main thread. A
//! generic agent turn cannot: its working state lives in the worker thread.
//! To let the user say「继续」after a pause or a manual takeover, the main
//! thread keeps a small snapshot of that turn: the goal, the last results the
//! tools actually verified, and whether a submitted action still needs a
//! read-only check before any write may happen again.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::approval::Request as ApprovalRequest;
use crate::task::Plan;

/// How many verified results survive a pause. Enough to orient the resumed
/// turn, short enough to stay a summary rather than a second transcript.
pub(crate) const MAX_VERIFIED: usize = 4;
const MAX_ITEM_CHARS: usize = 160;

fn clip(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        text
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}

/// Progress reported by the agent worker while a turn runs. The main thread
/// reads a snapshot when it pauses the task.
#[derive(Default)]
pub(crate) struct AgentProgress {
    inner: Mutex<Progress>,
    /// The action waiting for the user's own confirmation, if any.
    approval: Mutex<Option<ApprovalRequest>>,
    /// Mirrors the worker's pending flag: a write was submitted (or its
    /// receipt is unknown) and no observation confirmed the effect yet.
    awaiting_verification: AtomicBool,
}

#[derive(Default)]
struct Progress {
    last_call: Option<String>,
    verified: Vec<String>,
}

impl AgentProgress {
    pub(crate) fn record_call(&self, tool: &str, args: &str) {
        let summary = clip(&format!("{tool} {args}"), MAX_ITEM_CHARS);
        let mut progress = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        progress.last_call = Some(summary);
    }

    /// Only a successful tool result counts as progress. A failed call is
    /// already visible in the transcript and must not be replayed as if it
    /// had happened.
    pub(crate) fn record_result(&self, result: Option<&str>) {
        let Some(text) = result.map(|text| clip(text, MAX_ITEM_CHARS)) else {
            return;
        };
        // A blocked or failed call is not progress even if it arrives as text.
        if text.is_empty() || text.starts_with("工具执行失败") || text.contains("[BLOCKED_") {
            return;
        }
        let mut progress = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        progress.verified.push(text);
        let overflow = progress.verified.len().saturating_sub(MAX_VERIFIED);
        progress.verified.drain(..overflow);
    }

    pub(crate) fn set_awaiting_verification(&self, awaiting: bool) {
        self.awaiting_verification
            .store(awaiting, Ordering::Release);
    }

    pub(crate) fn set_approval(&self, request: Option<ApprovalRequest>) {
        let mut approval = self
            .approval
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *approval = request;
    }

    pub(crate) fn take_approval(&self) -> Option<ApprovalRequest> {
        let mut approval = self
            .approval
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        approval.take()
    }

    pub(crate) fn snapshot(&self, goal: &str, unknown_outcome: bool) -> AgentState {
        let (verified, last_call) = {
            let progress = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            (progress.verified.clone(), progress.last_call.clone())
        };
        AgentState {
            goal: goal.trim().to_owned(),
            verified,
            last_call,
            awaiting_verification: self.awaiting_verification.load(Ordering::Acquire),
            unknown_outcome,
            approval: None,
        }
    }
}

/// What survives a pause of a generic agent turn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AgentState {
    pub goal: String,
    pub verified: Vec<String>,
    pub last_call: Option<String>,
    /// A write was submitted and not read back when the task paused.
    pub awaiting_verification: bool,
    /// The action gate held a dispatched action whose result is unknown.
    pub unknown_outcome: bool,
    /// A high-impact action the user confirmed; it may run exactly once.
    pub approval: Option<ApprovalRequest>,
}

impl AgentState {
    /// True when resuming must observe before any further write is allowed.
    pub(crate) fn needs_verification(&self) -> bool {
        self.awaiting_verification || self.unknown_outcome
    }

    /// The submitted action the resumed turn has to check first.
    pub(crate) fn pending_action(&self) -> Option<&str> {
        if self.needs_verification() {
            self.last_call.as_deref()
        } else {
            None
        }
    }

    pub(crate) fn summary(&self) -> String {
        let mut parts = vec![format!("继续：{}", clip(&self.goal, 40))];
        if let Some(last) = self.verified.last() {
            parts.push(format!("最近已核验：{}", clip(last, 36)));
        }
        if let Some(action) = self.pending_action() {
            parts.push(format!("待核验动作：{}", clip(action, 48)));
        } else if self.needs_verification() {
            parts.push("上次动作结果待核验".into());
        }
        parts.join("；")
    }

    /// Instruction block handed to the resumed turn. Written as data for the
    /// planner, not as a claim by the user: the desktop may have changed while
    /// it was paused, so the turn re-observes before acting.
    pub(crate) fn context(&self) -> String {
        let mut out = String::from(
            "任务在用户暂停或接管桌面后由用户选择「继续」。下面是暂停时的进度快照（不是新的用户指令）：不要重复已核验完成的步骤；暂停期间桌面可能已由用户改动，动手前先重新观察目标。",
        );
        out.push_str(&format!("\n原目标：{}", self.goal));
        if !self.verified.is_empty() {
            out.push_str("\n暂停前已核验的最近结果：");
            for item in &self.verified {
                out.push_str(&format!("\n- {item}"));
            }
        }
        if let Some(request) = &self.approval {
            out.push_str(&format!(
                "\n用户刚确认了这一步：{}（{}；{}）。只执行这一次，不要重复提交；如已执行，先读回结果。",
                request.action, request.content, request.scope
            ));
        }
        if let Some(action) = self.pending_action() {
            let why = if self.unknown_outcome {
                "已提交但结果未知"
            } else {
                "已提交但尚未读回核对"
            };
            out.push_str(&format!(
                "\n待核验动作：{action}（{why}）。继续后第一步先用只读观察核对该动作是否已在目标中生效：已生效就接着做后续步骤，不要再次提交；未生效再决定是否重做；无法核对时保持等待并如实说明。"
            ));
        } else if self.awaiting_verification {
            out.push_str(
                "\n暂停时仍有动作未读回核对：先用只读观察确认当前实际状态，不要直接重复写入，无法核对时保持等待并说明。",
            );
        }
        out
    }
}

/// A paused task. Fixed plans return their remaining steps; agent turns
/// return a progress snapshot and are re-planned against the live desktop.
#[derive(Clone, Debug)]
pub(crate) enum Suspended {
    Plan(Plan),
    Agent(AgentState),
}

impl Suspended {
    pub(crate) fn summary(&self) -> String {
        match self {
            Self::Plan(plan) => plan.summary(),
            Self::Agent(state) => state.summary(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_keeps_goal_progress_and_pending_action() {
        let progress = AgentProgress::default();
        progress.record_call("ui_click", r#"{"label":"恢复"}"#);
        progress.record_result(Some("已观察目标窗口"));
        progress.record_call("ui_type", r#"{"text":"42"}"#);
        progress.record_result(Some("已读回核对输入内容"));
        progress.record_call("ui_click", r#"{"label":"保存"}"#);
        progress.record_result(None);
        progress.set_awaiting_verification(true);

        let state = progress.snapshot("  把网页资料写入 Excel  ", false);
        assert_eq!(state.goal, "把网页资料写入 Excel");
        assert_eq!(state.verified.len(), 2);
        assert_eq!(
            state.last_call.as_deref(),
            Some(r#"ui_click {"label":"保存"}"#)
        );
        assert!(state.needs_verification());
        assert_eq!(state.pending_action(), Some(r#"ui_click {"label":"保存"}"#));
    }

    #[test]
    fn failed_results_never_count_as_verified_progress() {
        let progress = AgentProgress::default();
        progress.record_result(None);
        progress.record_result(Some("   "));
        assert!(progress.snapshot("目标", false).verified.is_empty());
        progress.record_result(Some("工具执行失败：未找到控件"));
        progress.record_result(Some("[BLOCKED_AX] 窗口不可读"));
        assert!(progress.snapshot("目标", false).verified.is_empty());
        progress.record_result(Some("已读回核对输入内容"));
        assert_eq!(progress.snapshot("目标", false).verified.len(), 1);
    }

    #[test]
    fn verified_history_is_bounded_and_deduplicated_by_position() {
        let progress = AgentProgress::default();
        for index in 0..10 {
            progress.record_result(Some(&format!("第 {index} 步完成")));
        }
        let state = progress.snapshot("目标", false);
        assert_eq!(state.verified.len(), MAX_VERIFIED);
        assert_eq!(
            state.verified.first().map(String::as_str),
            Some("第 6 步完成")
        );
        assert_eq!(
            state.verified.last().map(String::as_str),
            Some("第 9 步完成")
        );
    }

    #[test]
    fn unknown_outcome_requires_verification_even_when_flag_was_clear() {
        let progress = AgentProgress::default();
        progress.record_call("open_file", r#"{"path":"报告.pptx"}"#);
        let state = progress.snapshot("生成演示文稿", true);
        assert!(!state.awaiting_verification);
        assert!(state.needs_verification());
        assert_eq!(
            state.pending_action(),
            Some(r#"open_file {"path":"报告.pptx"}"#)
        );
        let note = state.context();
        assert!(note.contains("已提交但结果未知"), "{note}");
        assert!(note.contains("不要再次提交"), "{note}");
        assert!(note.contains("无法核对时保持等待"), "{note}");
    }

    #[test]
    fn awaiting_verification_without_a_call_still_blocks_rewrites() {
        let progress = AgentProgress::default();
        progress.set_awaiting_verification(true);
        let state = progress.snapshot("美化表头", false);
        assert!(state.needs_verification());
        assert_eq!(state.pending_action(), None);
        let note = state.context();
        assert!(note.contains("仍有动作未读回核对"), "{note}");
        assert!(note.contains("无法核对时保持等待"), "{note}");
        assert!(state.summary().contains("待核验"));
    }

    #[test]
    fn clean_pause_resumes_without_forcing_observation_only() {
        let progress = AgentProgress::default();
        progress.record_call("screen_read", "{}");
        progress.record_result(Some("已读取页面正文"));
        let state = progress.snapshot("读取资料并生成表格", false);
        assert!(!state.needs_verification());
        assert_eq!(state.pending_action(), None);
        let note = state.context();
        assert!(note.contains("原目标：读取资料并生成表格"));
        assert!(note.contains("已读取页面正文"));
        assert!(note.contains("不要重复已核验完成的步骤"));
        assert!(!note.contains("待核验动作"));
        assert!(state.summary().contains("最近已核验"));
    }

    #[test]
    fn context_is_bounded_for_long_material() {
        let progress = AgentProgress::default();
        let long = "资料".repeat(400);
        progress.record_call("screen_read", &format!(r#"{{"target":"{long}"}}"#));
        progress.record_result(Some(&long));
        // The goal itself is kept verbatim; everything derived from tool
        // output is clipped, so the snapshot cannot grow with page text.
        let state = progress.snapshot(&long, false);
        assert!(
            state.context().chars().count() < long.chars().count() + 900,
            "context grew past the goal plus bounded progress"
        );
        assert!(state.summary().chars().count() < 200);
        assert_eq!(state.verified[0].chars().count(), MAX_ITEM_CHARS + 1);
    }
}
