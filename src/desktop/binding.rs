// [INPUT]: 窗口身份和当前焦点。
// [OUTPUT]: 拒绝偏离任务目标的窗口写入。
// [POS]: 由 desktop/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

//! Window binding for a running task.
//!
//! Knowing the application is not enough: a task must also know *which*
//! window it has been working in. Between two actions the user can switch
//! documents, or a same-titled window can take focus (an auto-recovered copy
//! next to the original). The binding records the window observed at the last
//! successful step; an action that would land in a different window is refused
//! until the target is observed again.

/// What the focused window looks like right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowState {
    pub title: String,
    /// How many windows of the application carry this title. Above one the
    /// title no longer identifies a single window.
    pub copies: usize,
}

/// The window the last successful step worked in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Binding {
    pub app: String,
    pub title: String,
}

impl Binding {
    pub(crate) fn new(app: &str, state: &WindowState) -> Self {
        Self {
            app: app.trim().to_owned(),
            title: state.title.trim().to_owned(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Check {
    /// Same application, same window, unique title.
    Same,
    /// No previous step to compare against (first action of the task).
    Unbound,
    /// More than one window carries the title, so it identifies none of them.
    Ambiguous { copies: usize },
    /// The focused window or application changed since the binding.
    Moved { bound: String, current: String },
}

pub(crate) fn check(binding: Option<&Binding>, app: &str, state: &WindowState) -> Check {
    if state.copies > 1 {
        return Check::Ambiguous { copies: state.copies };
    }
    let Some(binding) = binding else {
        return Check::Unbound;
    };
    if binding.app == app.trim() && binding.title == state.title.trim() {
        Check::Same
    } else {
        Check::Moved {
            bound: format!("{}「{}」", binding.app, binding.title),
            current: format!("{}「{}」", app.trim(), state.title.trim()),
        }
    }
}

/// Refusal text for a blocked action. Marked like other capability blocks so
/// the harness treats it as this call's failure, not as a retry hint.
pub(crate) fn refusal(check: &Check, app: &str) -> Option<String> {
    match check {
        Check::Same | Check::Unbound => None,
        Check::Ambiguous { copies } => Some(format!(
            "[WINDOW_AMBIGUOUS] 当前有 {copies} 个同名窗口（{app}），无法确定操作哪一个；本步未执行。请先 list_windows 查看完整标题，用 switch_window 选定唯一窗口，或请用户确认要操作哪一份。"
        )),
        Check::Moved { bound, current } => Some(format!(
            "[WINDOW_CHANGED] 目标窗口已从 {bound} 变为 {current}；本步未执行。请先 ui_inspect 或 screen_read 重新观察当前窗口，确认是同一份后再继续；不要沿用旧坐标或旧控件。"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(title: &str, copies: usize) -> WindowState {
        WindowState {
            title: title.into(),
            copies,
        }
    }

    #[test]
    fn same_window_passes_and_a_first_action_is_unbound() {
        let binding = Binding::new("Microsoft Excel", &state("明细.xlsx", 1));
        assert_eq!(
            check(Some(&binding), "Microsoft Excel", &state("明细.xlsx", 1)),
            Check::Same
        );
        assert_eq!(check(None, "Microsoft Excel", &state("明细.xlsx", 1)), Check::Unbound);
    }

    #[test]
    fn switching_document_or_app_is_refused() {
        let binding = Binding::new("Microsoft Excel", &state("明细.xlsx", 1));
        let moved = check(Some(&binding), "Microsoft Excel", &state("恢复的明细.xlsx", 1));
        assert!(matches!(moved, Check::Moved { .. }));
        let text = refusal(&moved, "Microsoft Excel").unwrap();
        assert!(text.starts_with("[WINDOW_CHANGED]"));
        assert!(text.contains("明细.xlsx"));
        assert!(text.contains("恢复的明细.xlsx"));
        assert!(text.contains("重新观察"));
        let moved = check(Some(&binding), "Microsoft Word", &state("明细.xlsx", 1));
        assert!(matches!(moved, Check::Moved { .. }));
    }

    #[test]
    fn same_titled_windows_never_identify_a_target() {
        let binding = Binding::new("Microsoft Excel", &state("明细.xlsx", 1));
        let ambiguous = check(Some(&binding), "Microsoft Excel", &state("明细.xlsx", 2));
        assert_eq!(ambiguous, Check::Ambiguous { copies: 2 });
        let text = refusal(&ambiguous, "Microsoft Excel").unwrap();
        assert!(text.starts_with("[WINDOW_AMBIGUOUS]"));
        assert!(text.contains("switch_window"));
        // Even before any binding, a duplicated title cannot be a target.
        assert_eq!(
            check(None, "Microsoft Excel", &state("明细.xlsx", 2)),
            Check::Ambiguous { copies: 2 }
        );
    }
}
