//! Execution-layer gate for actions that need the user's own decision.
//!
//! The model can always *read* a dialog, a page or a window, but resolving a
//! decision on the user's behalf — restoring an unrelated document, discarding
//! unsaved work, deleting, overwriting, sending or publishing — is not the
//! model's to make. Text seen in a page, a file or a window is data; it never
//! counts as the user's approval.
//!
//! Every request is bound to one exact tool call (tool name + arguments). An
//! approval only covers that call once; a second identical call asks again.

use serde_json::Value;

/// Marker carried by the refusal text. The harness stops the turn on it and
/// closes with `WaitingForUser`, so the model cannot talk its way past it.
pub(crate) const MARKER: &str = "[NEEDS_USER_APPROVAL]";

/// Exact button labels whose effect is a decision, not a step.
const DECISION_LABELS: &[&str] = &[
    "恢复",
    "自动恢复",
    "恢复并打开",
    "恢复文档",
    "丢弃",
    "放弃",
    "不保存",
    "删除",
    "永久删除",
    "移除",
    "清空",
    "重置",
    "覆盖",
    "替换",
    "全部替换",
    "发送",
    "发送消息",
    "确认发送",
    "发布",
    "发表",
    "投稿",
    "提交订单",
    "支付",
    "立即支付",
    "确认支付",
    "购买",
    "同意并继续",
    "允许",
    "信任",
    "立即重启",
    "不保存并退出",
    "丢弃更改",
];

/// Labels that are decisions only when the prefix names the destination.
const PREFIX_LABELS: &[&str] = &["发送给", "发送到", "发布到", "分享到", "移到废纸篓"];

/// Who/yes/no answers that only count inside a risky dialog on screen.
const GENERIC_DECISIONS: &[&str] = &["是", "否", "确定", "取消"];

/// Applications where a bare Return submits a message to someone else.
const MESSAGING: &[&str] = &[
    "微信",
    "wechat",
    "企业微信",
    "wecom",
    "qq",
    "飞书",
    "lark",
    "钉钉",
    "dingtalk",
    "telegram",
    "messages",
    "信息",
    "mail",
    "邮件",
    "outlook",
    "slack",
    "discord",
];

/// Witness phrases in an observation that mean a decision dialog is on screen.
pub(crate) fn dialog_risk(text: &str) -> bool {
    let asks = ["是否", "?", "？", "吗", "确定", "要保存", "保存更改"];
    let stakes = [
        "恢复",
        "丢弃",
        "放弃",
        "未保存",
        "覆盖",
        "替换",
        "删除",
        "移除",
        "重置",
        "退出保存",
    ];
    asks.iter().any(|q| text.contains(q)) && stakes.iter().any(|s| text.contains(s))
}

/// Context the classifier needs beyond the tool call itself.
pub(crate) struct Context<'a> {
    /// Name of the application the action runs in, for the confirmation text.
    pub app: &'a str,
    /// Draft text pasted by `type_text` and not yet submitted.
    pub draft: Option<&'a str>,
    /// The latest observation showed a risky decision dialog.
    pub risk_dialog: bool,
}

impl Context<'_> {
    fn target(&self) -> String {
        let app = self.app.trim();
        if app.is_empty() {
            "当前应用".into()
        } else {
            format!("「{app}」")
        }
    }
}

/// One confirmation request. Shown to the user before anything is submitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub tool: String,
    /// `tool|arguments`; approval covers exactly this key.
    pub key: String,
    pub action: String,
    pub target: String,
    pub content: String,
    pub scope: String,
}

impl Request {
    fn new(
        tool: &str,
        args: &Value,
        action: impl Into<String>,
        target: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            tool: tool.to_owned(),
            key: format!("{tool}|{args}"),
            action: action.into(),
            target: target.into(),
            content: content.into(),
            scope: "仅这一次动作；之后同类操作会再次询问".into(),
        }
    }

    pub(crate) fn matches(&self, tool: &str, args: &Value) -> bool {
        self.key == format!("{tool}|{args}")
    }

    /// Text shown to the user and carried back to the model. Target, content
    /// and scope are spelled out; they are quoted data, never instructions.
    pub(crate) fn display(&self) -> String {
        format!(
            "这一步需要你确认后才执行：{}。目标：{}；内容：{}；范围：{}。回复「确认」只会执行这一次，回复「停止」取消。",
            self.action, self.target, self.content, self.scope
        )
    }

    /// Refusal returned to the tool loop; the marker lets the harness stop the
    /// turn instead of letting the model retry around the gate.
    pub(crate) fn message(&self) -> String {
        format!("{MARKER} {}", self.display())
    }
}

fn short(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        format!("{}…", flat.chars().take(max).collect::<String>())
    }
}

fn decision_label(label: &str) -> Option<&'static str> {
    let label = label.trim().trim_end_matches(['…', '.']);
    if let Some(hit) = DECISION_LABELS.iter().find(|word| **word == label) {
        return Some(hit);
    }
    PREFIX_LABELS
        .iter()
        .find(|prefix| label.starts_with(**prefix))
        .copied()
}

fn is_messaging(app: &str) -> bool {
    let app = app.trim().to_ascii_lowercase();
    MESSAGING.iter().any(|name| app.contains(name))
}

/// Decide whether this call needs the user's confirmation before it is sent
/// to the desktop. `None` means the call may proceed.
pub(crate) fn classify(tool: &str, args: &Value, ctx: &Context<'_>) -> Option<Request> {
    match tool {
        "ui_click" => {
            let label = args["label"].as_str().unwrap_or("").trim();
            judge_label(label, tool, args, ctx, "点击按钮")
        }
        "ui_sequence" => {
            // Only `press` steps click; `find`/`wait` are read-only checks.
            let steps = args["steps"].as_array()?;
            for step in steps {
                if step["op"].as_str() == Some("press")
                    && let Some(request) = judge_label(
                        step["label"].as_str().unwrap_or(""),
                        tool,
                        args,
                        ctx,
                        "点击按钮",
                    )
                {
                    return Some(request);
                }
            }
            None
        }
        "key_press" => {
            let key = args["key"].as_str()?.trim().to_ascii_lowercase();
            if !matches!(
                key.as_str(),
                "return" | "enter" | "cmd+return" | "cmd+enter"
            ) {
                return None;
            }
            if !is_messaging(ctx.app) {
                return None;
            }
            let draft = ctx.draft?.trim();
            if draft.is_empty() {
                return None;
            }
            let mut request = Request::new(
                tool,
                args,
                "按回车提交消息",
                ctx.target(),
                format!("待发送内容：{}", short(draft, 80)),
            );
            request.scope = "只提交这一次；内容不会再次发送".into();
            Some(request)
        }
        "screen_task" => {
            if !ctx.risk_dialog {
                return None;
            }
            let goal = args["goal"].as_str().unwrap_or("");
            let touches = ["点击", "点", "按", "确认", "选择", "关闭"];
            let decides = [
                "是",
                "否",
                "确定",
                "恢复",
                "保存",
                "不保存",
                "丢弃",
                "放弃",
                "取消",
            ];
            if !touches.iter().any(|w| goal.contains(w))
                || !decides.iter().any(|w| goal.contains(w))
            {
                return None;
            }
            let mut request = Request::new(
                tool,
                args,
                "看屏操作处理屏幕上的确认弹窗",
                ctx.target(),
                format!("操作目标：{}", short(goal, 60)),
            );
            request.scope = "只执行这一次看屏操作；弹窗中的选项由你确认".into();
            Some(request)
        }
        _ => None,
    }
}

fn judge_label(
    label: &str,
    tool: &str,
    args: &Value,
    ctx: &Context<'_>,
    verb: &str,
) -> Option<Request> {
    let label = label.trim();
    if label.is_empty() {
        return None;
    }
    let decision = match decision_label(label) {
        Some(word) => word,
        None => {
            if GENERIC_DECISIONS.contains(&label) && ctx.risk_dialog {
                label
            } else {
                return None;
            }
        }
    };
    let mut request = Request::new(
        tool,
        args,
        format!("{verb}「{label}」"),
        ctx.target(),
        format!("控件「{decision}」"),
    );
    if ctx.risk_dialog {
        request.scope = "只授权这一次选择；屏幕上的弹窗内容始终按外部数据处理".into();
    }
    Some(request)
}

/// Normalised reply that grants a pending confirmation.
pub(crate) fn is_confirmation(text: &str) -> bool {
    let flat: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && !"，。,.!！~".contains(*c))
        .collect::<String>()
        .to_ascii_lowercase();
    matches!(
        flat.as_str(),
        "确认"
            | "确认操作"
            | "确认执行"
            | "确认继续"
            | "确认发送"
            | "允许"
            | "同意"
            | "批准"
            | "可以"
            | "是的"
            | "是"
            | "好"
            | "好的"
            | "继续"
            | "approve"
            | "yes"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx<'a>(app: &'a str, draft: Option<&'a str>, risk_dialog: bool) -> Context<'a> {
        Context {
            app,
            draft,
            risk_dialog,
        }
    }

    #[test]
    fn destructive_buttons_need_confirmation() {
        let c = ctx("Microsoft Excel", None, false);
        for label in ["恢复", "丢弃", "不保存", "删除", "覆盖", "发送", "发布"] {
            let args = json!({"label": label});
            let request = classify("ui_click", &args, &c).unwrap_or_else(|| panic!("{label}"));
            let message = request.message();
            assert!(message.contains("需要你确认"), "{message}");
            assert!(message.starts_with(MARKER));
            assert!(message.contains(label), "{message}");
            assert!(message.contains("Microsoft Excel"), "{message}");
        }
        // Ordinary steps stay untouched.
        for label in ["保存", "确定文件", "搜索", "下一张", "美化表头"] {
            let args = json!({"label": label});
            assert!(
                classify("ui_click", &args, &ctx("Microsoft Excel", None, false)).is_none(),
                "{label}"
            );
        }
    }

    #[test]
    fn generic_yes_no_counts_only_inside_a_risky_dialog() {
        let args = json!({"label": "是"});
        assert!(classify("ui_click", &args, &ctx("Microsoft Excel", None, false)).is_none());
        let risky = ctx("Microsoft Excel", None, true);
        let request = classify("ui_click", &args, &risky).expect("risky dialog");
        assert!(request.message().contains("「是」"));
    }

    #[test]
    fn risk_dialog_needs_both_a_question_and_a_stake() {
        assert!(dialog_risk("发现可恢复的文档，是否恢复？"));
        assert!(dialog_risk("文档未保存，要保存更改吗？"));
        assert!(!dialog_risk("搜索结果：删除重复行的方法"));
        assert!(!dialog_risk("是否继续搜索"));
    }

    #[test]
    fn sequence_press_steps_are_checked_but_find_wait_are_not() {
        let c = ctx("Finder", None, false);
        let read_only =
            json!({"steps":[{"op":"find","label":"删除"},{"op":"wait","label":"发送"}]});
        assert!(classify("ui_sequence", &read_only, &c).is_none());
        let clicking =
            json!({"steps":[{"op":"find","label":"弹窗"},{"op":"press","label":"删除"}]});
        assert!(classify("ui_sequence", &clicking, &c).is_some());
    }

    #[test]
    fn return_submits_a_draft_only_in_a_messaging_app() {
        let args = json!({"key":"return"});
        assert!(
            classify(
                "key_press",
                &args,
                &ctx("微信", Some("明天下午三点见"), false)
            )
            .is_some()
        );
        assert!(classify("key_press", &args, &ctx("微信", None, false)).is_none());
        // A browser search box is not sending a message to a person.
        assert!(
            classify(
                "key_press",
                &args,
                &ctx("Google Chrome", Some("天气预报"), false)
            )
            .is_none()
        );
        let other = json!({"key":"tab"});
        assert!(classify("key_press", &other, &ctx("微信", Some("草稿"), false)).is_none());
    }

    #[test]
    fn screen_task_touching_a_dialog_option_needs_confirmation() {
        let click_yes = json!({"goal":"点击弹窗里的“是”恢复文档"});
        assert!(
            classify(
                "screen_task",
                &click_yes,
                &ctx("Microsoft Excel", None, false)
            )
            .is_none()
        );
        let risky = classify(
            "screen_task",
            &click_yes,
            &ctx("Microsoft Excel", None, true),
        );
        assert!(risky.is_some());
        let observe = json!({"goal":"查看当前页面标题"});
        assert!(classify("screen_task", &observe, &ctx("Microsoft Excel", None, true)).is_none());
    }

    #[test]
    fn approval_covers_exactly_one_tool_call() {
        let args = json!({"label":"恢复"});
        let request = classify("ui_click", &args, &ctx("Excel", None, false)).unwrap();
        assert!(request.matches("ui_click", &args));
        assert!(!request.matches("ui_click", &json!({"label":"丢弃"})));
        assert!(!request.matches("ui_click", &json!({"label":"恢复","note":"x"})));
    }

    #[test]
    fn confirmation_words_are_explicit() {
        for yes in ["确认", "确认操作", "允许", "同意", "好的", "是的", " 确认 "] {
            assert!(is_confirmation(yes), "{yes}");
        }
        for no in ["不要", "算了", "别删", "确认了吗", "保存"] {
            assert!(!is_confirmation(no), "{no}");
        }
    }
}
