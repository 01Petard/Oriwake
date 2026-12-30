// [INPUT]: 工具名称、参数与回执。
// [OUTPUT]: 生成折叠步骤及耗时文案。
// [POS]: 由 native/transcript.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

// Tolerant JSON value reader: agent log details are shortened before logging.
fn arg(args: &str, key: &str) -> String {
    let needle = format!("\"{key}\":\"");
    let Some(start) = args.find(&needle) else {
        return String::new();
    };
    let rest = &args[start + needle.len()..];
    let mut out = String::new();
    let mut escaped = false;
    for c in rest.chars() {
        if escaped {
            if c != '"' && c != '\\' {
                out.push('\\');
            }
            out.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            break;
        } else {
            out.push(c);
        }
    }
    out
}

pub(super) fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}

fn short_url(raw: &str) -> String {
    let rest = raw.split("://").nth(1).unwrap_or(raw);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    clip(rest.trim_end_matches('/'), 30)
}

fn trimmed_num(v: f64, decimals: usize) -> String {
    let text = format!("{v:.decimals$}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub(super) fn format_tokens(n: u64) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{}K", trimmed_num(n as f64 / 1_000., 1))
    } else {
        format!("{}M", trimmed_num(n as f64 / 1_000_000., 2))
    }
}

pub(super) fn format_elapsed(secs: f64) -> String {
    let secs = secs.max(0.);
    if secs < 60. {
        return format!("{:.1}s", secs);
    }
    let total = secs.round() as u64;
    if total < 3_600 {
        format!("{}m{:02}s", total / 60, total % 60)
    } else {
        format!("{}h{:02}m", total / 3_600, (total % 3_600) / 60)
    }
}

pub(super) struct ToolView {
    pub(super) symbol: &'static str,
    pub(super) action: String,
    pub(super) detail: String,
}

pub(super) fn tool_view(name: &str, args: &str) -> ToolView {
    let (symbol, action, detail): (&'static str, String, String) = match name {
        "web_search" => ("magnifyingglass", "搜索".into(), clip(&arg(args, "query"), 26)),
        "browser_search" => ("globe", "在浏览器搜索".into(), clip(&arg(args, "query"), 24)),
        "list_running_apps" => ("rectangle.stack", "查看运行中的应用".into(), String::new()),
        "open_app" if args.contains("\"running_only\":true") => (
            "arrow.left.arrow.right",
            "切换应用".into(),
            clip(&arg(args, "name"), 20),
        ),
        "open_app" => ("arrow.up.forward.app", "打开应用".into(), clip(&arg(args, "name"), 20)),
        "open_url" => ("link", "打开网页".into(), short_url(&arg(args, "url"))),
        "read_page" => ("doc.text", "读取网页".into(), short_url(&arg(args, "url"))),
        crate::documents::workbook::TOOL => ("chart.bar", "生成 Excel 图表".into(), clip(&arg(args, "title"), 20)),
        crate::documents::presentation::TOOL => (
            "rectangle.on.rectangle",
            "生成 PowerPoint".into(),
            clip(&arg(args, "title"), 20),
        ),
        crate::documents::workbook::TABLE_TOOL => {
            ("tablecells", "生成 Excel 表格".into(), clip(&arg(args, "title"), 20))
        }
        crate::documents::workbook_edit::TOOL => ("paintbrush", "美化工作表".into(), clip(&arg(args, "sheet"), 20)),
        crate::documents::workbook_edit::EDIT_TOOL => (
            "tablecells.badge.ellipsis",
            "编辑工作表".into(),
            clip(&arg(args, "sheet"), 20),
        ),
        crate::documents::word::TOOL => ("doc.richtext", "生成 Word 文档".into(), clip(&arg(args, "title"), 20)),
        "screen_read" => ("eye", "读取当前画面".into(), "直接识别文字".into()),
        "screen_task" => ("display", "看屏操作".into(), clip(&arg(args, "goal"), 24)),
        "ui_sequence" => ("list.bullet", "执行短流程".into(), "逐步核验，条件不符即停止".into()),
        "write_desktop_file" => {
            let ext = if arg(args, "ext") == "md" { ".md" } else { "" };
            (
                "square.and.pencil",
                "保存到桌面".into(),
                format!("{}{ext}", clip(&arg(args, "title"), 20)),
            )
        }
        "find_apps" => (
            "magnifyingglass.circle",
            "查找应用".into(),
            clip(&arg(args, "keyword"), 20),
        ),
        "ui_inspect" => ("eye", "观察窗口".into(), String::new()),
        "ui_find" => ("scope", "定位".into(), clip(&arg(args, "label"), 20)),
        "ui_click" => ("cursorarrow.click", "点击".into(), clip(&arg(args, "label"), 20)),
        "ui_wait" => ("hourglass", "等待".into(), clip(&arg(args, "label"), 20)),
        "ui_type" => ("pencil", "填写".into(), clip(&arg(args, "label"), 20)),
        "ui_check" => (
            "checkmark.square",
            if arg(args, "checked") == "true" {
                "勾选".into()
            } else {
                "取消勾选".into()
            },
            clip(&arg(args, "label"), 20),
        ),
        "type_text" => ("keyboard", "输入文字".into(), clip(&arg(args, "text"), 22)),
        "key_press" => ("keyboard", "按键".into(), clip(&arg(args, "key"), 14)),
        other => ("wrench.and.screwdriver", clip(other, 16), String::new()),
    };
    ToolView { symbol, action, detail }
}

pub(super) fn failed_note(detail: &str) -> bool {
    detail.starts_with("工具执行失败")
        || detail.starts_with("已取消")
        || detail.starts_with("未找到")
        || detail.starts_with("错误")
        || detail.starts_with("缺少")
}

pub(super) unsafe fn make_step(parent: Obj, tv: ToolView, state: State) -> Step {
    let tint = match state {
        State::Running => rgb(blue().0, blue().1, blue().2),
        State::Info | State::Done => text_faint(),
        State::Failed => danger(),
    };
    let icon = symbol_image(tv.symbol, 10.5, tint);
    let icon = add(parent, icon, rect(0., 0., 15., 15.));
    let action = make_label(parent, &tv.action, STEP_SIZE, 0.30, text_muted(), true);
    let detail = make_label(parent, &tv.detail, STEP_SIZE, 0.0, text_faint(), true);
    let inline = if tv.detail.is_empty() {
        tv.action.clone()
    } else {
        format!("{} {}", tv.action, tv.detail)
    };
    Step {
        icon,
        action,
        detail,
        action_text: tv.action,
        inline,
        inline_detail: tv.detail,
        state,
        symbol: tv.symbol,
        y: 0.,
    }
}

pub(super) unsafe fn restyle_step(step: &Step) {
    let (color, symbol) = match step.state {
        State::Running => (rgb(blue().0, blue().1, blue().2), step.symbol),
        State::Info | State::Done => (text_faint(), step.symbol),
        State::Failed => (danger(), "exclamationmark.triangle"),
    };
    let image: Obj = msg_send![
        class!(NSImage),
        imageWithSystemSymbolName: &*ns(symbol),
        accessibilityDescription: &*ns("")
    ];
    if !image.is_null() {
        let cfg: Obj = msg_send![
            class!(NSImageSymbolConfiguration),
            configurationWithPointSize: 10.5f64,
            weight: 0.28f64
        ];
        let sym: Obj = msg_send![image, imageWithSymbolConfiguration: cfg];
        let _: () = msg_send![step.icon, setImage: sym];
    }
    let _: () = msg_send![step.icon, setContentTintColor: color];
}
