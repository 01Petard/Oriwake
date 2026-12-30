// [INPUT]: 任务执行结果。
// [OUTPUT]: 区分已完成、部分完成和待核实状态。
// [POS]: 由 desktop/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

//! Task-level terminal outcome.
//!
//! The transcript card, the local archive and the acceptance report all read
//! this single definition. Before it, the terminal state travelled as Chinese
//! label strings produced in one place and string-matched in two others, so a
//! new state could silently fall through to the wrong card.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskOutcome {
    /// Goal reached and the result was read back.
    Completed,
    /// Verified partial result survived, the desktop half did not finish.
    Partial,
    /// The system needs the user to decide or clear something first.
    WaitingForUser,
    /// An action was submitted but its result could not be verified.
    NeedsReview,
    /// The user took the desktop back before the task finished.
    TakenOver,
    /// Nothing verified, nothing to hand back.
    Failed,
}

impl TaskOutcome {
    pub const ALL: [Self; 6] = [
        Self::Completed,
        Self::Partial,
        Self::WaitingForUser,
        Self::NeedsReview,
        Self::TakenOver,
        Self::Failed,
    ];

    /// Stable machine code used by logs, performance records and the
    /// acceptance report.
    pub fn code(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Partial => "partial",
            Self::WaitingForUser => "waiting_user",
            Self::NeedsReview => "needs_review",
            Self::TakenOver => "taken_over",
            Self::Failed => "failed",
        }
    }

    /// Chat channel label. This is the only place these labels are spelled out.
    pub fn label(self) -> &'static str {
        match self {
            Self::Completed => "Oriwake",
            Self::Partial => "Oriwake · 部分完成",
            Self::WaitingForUser => "Oriwake · 等待处理",
            Self::NeedsReview => "Oriwake · 待核验",
            Self::TakenOver => "Oriwake · 已接管",
            Self::Failed => "Oriwake · 未完成",
        }
    }

    /// Step title on the execution card.
    pub fn title(self) -> &'static str {
        match self {
            Self::Completed => "完成",
            Self::Partial => "部分完成",
            Self::WaitingForUser => "等待你处理",
            Self::NeedsReview => "等待核验",
            Self::TakenOver => "你已接管",
            Self::Failed => "未完成",
        }
    }

    /// Status-bar line the turn closes on.
    pub fn progress(self) -> &'static str {
        match self {
            Self::Completed => "已完成",
            Self::Partial => "部分完成 · 可继续处理",
            Self::WaitingForUser => "等待你处理 · 处理后说「继续」",
            Self::NeedsReview => "等待核验 · 可补充指令",
            Self::TakenOver => "你已接管 · 说「继续」可恢复",
            Self::Failed => "未完成",
        }
    }

    /// Prefix of the archived task record.
    pub fn record_prefix(self) -> &'static str {
        match self {
            Self::Completed => "[桌面任务] 结果：",
            Self::Partial => "[桌面任务] 部分完成：",
            Self::WaitingForUser => "[桌面任务] 等待处理：",
            Self::NeedsReview => "[桌面任务] 待核验：",
            Self::TakenOver => "[桌面任务] 已接管：",
            Self::Failed => "[桌面任务] 未完成：",
        }
    }

    pub fn is_success(self) -> bool {
        matches!(self, Self::Completed)
    }

    /// SF Symbol the execution card uses for this state.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Completed => "checkmark.circle",
            Self::Partial | Self::NeedsReview => "exclamationmark.circle",
            Self::WaitingForUser => "hand.raised.circle",
            Self::TakenOver => "hand.raised",
            Self::Failed => "xmark.circle",
        }
    }

    /// True when the result may be presented as verified content.
    #[cfg(test)]
    pub fn has_result(self) -> bool {
        matches!(self, Self::Completed | Self::Partial)
    }

    #[cfg(test)]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|outcome| outcome.code() == code)
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|outcome| outcome.label() == label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_labels_are_unique_and_round_trip() {
        for outcome in TaskOutcome::ALL {
            assert_eq!(TaskOutcome::from_code(outcome.code()), Some(outcome));
            assert_eq!(TaskOutcome::from_label(outcome.label()), Some(outcome));
            assert_eq!(
                TaskOutcome::ALL
                    .iter()
                    .filter(|other| other.label() == outcome.label())
                    .count(),
                1,
                "duplicate label {}",
                outcome.label()
            );
        }
        assert_eq!(TaskOutcome::from_label("已停止"), None);
        assert_eq!(TaskOutcome::from_code("bogus"), None);
    }

    #[test]
    fn only_completed_counts_as_success() {
        assert!(TaskOutcome::Completed.is_success());
        assert!(TaskOutcome::Completed.has_result());
        assert!(TaskOutcome::Partial.has_result());
        for outcome in [
            TaskOutcome::WaitingForUser,
            TaskOutcome::NeedsReview,
            TaskOutcome::TakenOver,
            TaskOutcome::Failed,
        ] {
            assert!(!outcome.is_success());
            assert!(!outcome.has_result());
        }
    }
}
