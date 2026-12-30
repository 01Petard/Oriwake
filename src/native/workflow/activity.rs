// [INPUT]: 工具调用与回执。
// [OUTPUT]: 摘要显示当前任务步骤。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// One-line operation summary for the compact bar: the agent's raw log is
// verbose, so map each tool call to a short Chinese caption the user can
// follow while the task runs. Returns the text shown in the status line.
pub(super) fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}
pub(super) fn arg(args: &str, key: &str) -> String {
    // Tool arguments arrive shortened from JSON; scan the value tolerantly so
    // truncated payloads still yield a readable prefix.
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
pub(in crate::native) fn agent_activity(kind: &str, detail: &str, steps: &mut usize) -> String {
    match kind {
        "智能体 · 调用" => {
            *steps += 1;
            let (name, args) = detail.split_once(' ').unwrap_or((detail, ""));
            let action = match name {
                "web_search" => format!("搜索「{}」", clip(&arg(args, "query"), 12)),
                "browser_search" => format!("在浏览器搜索「{}」", clip(&arg(args, "query"), 10)),
                "browser_tabs" => format!("浏览器标签页 {}", clip(&arg(args, "action"), 8)),
                "open_app" => format!("打开「{}」", clip(&arg(args, "name"), 12)),
                "open_url" => format!("打开网页 {}", clip(&arg(args, "url"), 18)),
                "read_page" => {
                    let url = arg(args, "url");
                    let host = url.split("://").nth(1).unwrap_or(&url).split('/').nth(1).unwrap_or("");
                    if host.is_empty() {
                        "读取网页".into()
                    } else {
                        format!("读取网页 {}", clip(host, 16))
                    }
                }
                "ui_find" => format!("定位「{}」", clip(&arg(args, "label"), 12)),
                "ui_inspect" => "观察目标窗口".into(),
                "ui_click" => format!("点击「{}」", clip(&arg(args, "label"), 12)),
                "ui_wait" => format!("等待「{}」", clip(&arg(args, "label"), 12)),
                "ui_type" => format!("填写「{}」", clip(&arg(args, "label"), 12)),
                "ui_check" => format!(
                    "{}「{}」",
                    if arg(args, "checked") == "true" {
                        "勾选"
                    } else {
                        "取消勾选"
                    },
                    clip(&arg(args, "label"), 12)
                ),
                "type_text" => "输入文字".into(),
                "key_press" => format!("按下 {}", clip(&arg(args, "key"), 10)),
                "screen_read" => "读取当前画面".into(),
                "screen_task" => format!("看屏操作「{}」", clip(&arg(args, "goal"), 14)),
                crate::documents::workbook::TOOL => "生成 Excel 图表".into(),
                crate::documents::workbook::TABLE_TOOL => "生成 Excel 表格".into(),
                crate::documents::presentation::TOOL => "生成 PowerPoint".into(),
                crate::documents::workbook_edit::TOOL => format!("美化工作表「{}」", clip(&arg(args, "sheet"), 10)),
                crate::documents::workbook_edit::EDIT_TOOL => {
                    format!("编辑工作表「{}」", clip(&arg(args, "sheet"), 10))
                }
                crate::documents::word::TOOL => format!("生成 Word 文档「{}」", clip(&arg(args, "title"), 10)),
                "write_desktop_file" => {
                    let ext = if arg(args, "ext") == "md" { ".md" } else { "" };
                    format!("保存桌面文件「{}{ext}」", clip(&arg(args, "title"), 10))
                }
                "find_apps" => "查找本机应用".into(),
                "finish" => "整理最终结果".into(),
                "" => "执行操作".into(),
                other => format!("调用 {}", clip(other, 16)),
            };
            format!("第 {} 步 · {}", *steps, action)
        }
        "智能体 · 结果" if detail.starts_with("工具执行失败") || detail.starts_with("[BLOCKED_") => {
            format!("第 {} 步未完成 · 检查原因", (*steps).max(1))
        }
        "智能体 · 结果" => format!("第 {} 步返回 · 判断下一步", (*steps).max(1)),
        "智能体 · 补充" => "收到补充 · 调整执行".into(),
        "智能体 · 阶段" => detail.to_owned(),
        _ => clip(detail, 20),
    }
}
#[test]
fn agent_steps_read_as_operations() {
    let mut steps = 0;
    assert_eq!(
        agent_activity("智能体 · 调用", r#"web_search {"query":"今日天气"}"#, &mut steps),
        "第 1 步 · 搜索「今日天气」"
    );
    assert_eq!(
        agent_activity("智能体 · 结果", "关键词「今日天气」的搜索结果：…", &mut steps),
        "第 1 步返回 · 判断下一步"
    );
    assert_eq!(
        agent_activity("智能体 · 阶段", "已取得浏览器资料 · 正在整理交付", &mut steps),
        "已取得浏览器资料 · 正在整理交付"
    );
    assert_eq!(
        agent_activity("智能体 · 调用", r#"ui_click {"label":"发送"}"#, &mut steps),
        "第 2 步 · 点击「发送」"
    );
    // Truncated payloads still surface the readable label.
    assert_eq!(
        agent_activity(
            "智能体 · 调用",
            r#"write_desktop_file {"title":"周报汇总","content":"很长…"#,
            &mut steps
        ),
        "第 3 步 · 保存桌面文件「周报汇总」"
    );
    assert_eq!(
        agent_activity(
            "智能体 · 调用",
            r#"screen_task {"goal":"点击搜索框并输入 小白"}"#,
            &mut steps
        ),
        "第 4 步 · 看屏操作「点击搜索框并输入 小白」"
    );
}
