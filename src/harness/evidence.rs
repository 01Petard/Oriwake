// [INPUT]: 用户目标与工具结果。
// [OUTPUT]: 判定检索意图及有效写入证据。
// [POS]: 由 harness/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
pub(super) fn needs_desktop_file(goal: &str) -> bool {
    goal.contains("桌面")
        && !["文件夹", "快捷方式", "不要放到", "不要放在", "不要存到", "不要创建"]
            .iter()
            .any(|w| goal.contains(w))
        && [
            "整理", "资料", "内容", "总结", "报告", "文档", "笔记", "搜索", "结果", "文章", "md", "txt", "markdown",
            "文本",
        ]
        .iter()
        .any(|w| goal.to_ascii_lowercase().contains(w))
        && [
            "保存",
            "存到",
            "存放",
            "放到",
            "放在",
            "写到",
            "写入",
            "生成",
            "输出",
            "导出",
            "创建",
            "新建",
            "整理到",
            "整理成",
        ]
        .iter()
        .any(|w| goal.contains(w))
        && !["不要保存", "不用保存", "无需保存", "不要写入", "不要生成"]
            .iter()
            .any(|w| goal.contains(w))
}

pub(super) fn short(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= 90 {
        return text.to_owned();
    }
    let head: String = text.chars().take(90).collect();
    format!("{head}…")
}

// Goals that only look something up should use the visible browser first.
pub(super) fn lookup_only(goal: &str) -> bool {
    if crate::desktop::navigation::scoped_lookup(goal) {
        return false;
    }
    let goal = goal.trim();
    if ["不要打开浏览器", "别打开浏览器", "不用打开浏览器", "后台搜索", "后台查"]
        .iter()
        .any(|w| goal.contains(w))
    {
        return false;
    }
    let search = [
        "搜索",
        "搜一下",
        "搜一搜",
        "搜下",
        "查一下",
        "查一查",
        "查查",
        "查询",
        "查找",
        "上网查",
        "联网查",
        "百度一下",
    ]
    .iter()
    .any(|w| goal.contains(w));
    if !search {
        return false;
    }
    let lower = goal.to_ascii_lowercase();
    ![
        "桌面",
        "保存",
        "写入",
        "写到",
        "存到",
        "放到",
        "整理",
        "总结",
        "汇总",
        "报告",
        "文档",
        "文件",
        "markdown",
        "md文档",
        "md文件",
        ".md",
        "excel",
        "图表",
        "表格",
        "word",
        "ppt",
        "笔记",
        "发消息",
        "发送",
        "微信",
        "点击",
        "勾选",
        "填写",
        "新建",
        "创建",
    ]
    .iter()
    .any(|w| lower.contains(w))
}

pub(super) fn visible_browser_call(name: &str, args: &Value, ok: bool) -> bool {
    if !ok {
        return false;
    }
    match name {
        "browser_search" => true,
        "open_url" => args["url"].as_str().is_some_and(|u| {
            ["baidu.com", "bing.com", "google.com", "sogou.com", "so.com"]
                .iter()
                .any(|h| u.contains(h))
        }),
        _ => false,
    }
}

pub(super) fn browser_search_read(outcome: &Result<String, String>) -> bool {
    outcome.as_ref().is_ok_and(|text| {
        text.lines()
            .next()
            .is_some_and(|line| line == crate::native::BROWSER_SEARCH_READ_MARKER)
    })
}

// Browser evidence describes the latest known navigation, not every
// observation that happens to run afterwards. A successful new search is a
// new navigation and replaces old evidence. Empty screen/scroll reads and
// failed calls are not evidence that the page was lost.
pub(super) fn next_browser_evidence(previous: bool, call_name: &str, succeeded: bool, browser_content: bool) -> bool {
    if !succeeded {
        return previous;
    }
    match call_name {
        "browser_search" => browser_content,
        "screen_read" | "ui_scroll" => previous || browser_content,
        _ => previous,
    }
}

pub(super) fn research_delivery(goal: &str) -> bool {
    if crate::desktop::navigation::scoped_lookup(goal) {
        return false;
    }
    if [
        "不要打开浏览器",
        "别打开浏览器",
        "不用打开浏览器",
        "后台搜索",
        "后台查",
        "不要操作",
        "不用操作",
        "只回答",
        "直接回答",
    ]
    .iter()
    .any(|word| goal.contains(word))
    {
        return false;
    }
    let research = [
        "搜索",
        "搜一下",
        "搜一搜",
        "搜下",
        "查一下",
        "查一查",
        "查查",
        "查询",
        "查找",
        "上网查",
        "联网查",
        "百度一下",
        "研究",
        "查阅",
        "看看",
        "了解",
    ]
    .iter()
    .any(|word| goal.contains(word));
    let deliver = [
        "放到",
        "放在",
        "放进",
        "放入",
        "写入",
        "写到",
        "写进",
        "输入到",
        "输入进",
        "填入",
        "填到",
        "填进",
        "粘贴到",
        "粘贴进",
        "发给",
        "发送到",
        "交付到",
        "整理到",
        "整理成",
    ]
    .iter()
    .any(|word| goal.contains(word));
    let target = [
        "输入框",
        "编辑区",
        "文本框",
        "正文区",
        "消息框",
        "聊天框",
        "对话框",
        "app",
        "应用",
        "窗口",
        "codex",
        "chatgpt",
        "微信",
        "文档",
        "邮件",
    ]
    .iter()
    .any(|word| goal.to_ascii_lowercase().contains(word));
    let explicit_completion = ["不要发送", "别发送", "不用发送", "先不要发送", "只写入"]
        .iter()
        .any(|word| goal.contains(word));
    research && deliver && (target || explicit_completion)
}

pub(super) fn compact_text(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_alphanumeric() || ('\u{4e00}'..='\u{9fff}').contains(c))
        .flat_map(char::to_lowercase)
        .collect()
}

pub(super) fn tool_succeeded(outcome: &Result<String, String>) -> bool {
    outcome.as_ref().is_ok_and(|text| {
        let first = text.lines().next().unwrap_or("").trim();
        !text.trim().is_empty()
            && !first.starts_with("工具执行失败")
            && !first.starts_with("[BLOCKED_")
            && !text.starts_with("未执行")
            && !text.starts_with("已阻止")
    })
}

// A successful AXValue write receipt is already the verification result from
// the native writer. Keep this check deliberately narrow: only receipts that
// explicitly state a complete AXValue readback may feed the local completion
// shortcut, so an OCR or focus-only observation can never be mistaken for it.
pub(crate) fn exact_write_readback(tool_name: &str, outcome: &Result<String, String>) -> bool {
    if !tool_succeeded(outcome) {
        return false;
    }
    let text = outcome.as_ref().map(String::as_str).unwrap_or("");
    match tool_name {
        "ui_type" => {
            text.contains("精确读回")
                && (text.contains("AXValue 与预期完整一致") || text.contains("AXValue 与预期完全一致"))
        }
        "type_text" => {
            text.contains("AXValue 精确读回")
                && (text.contains("内容与预期完整一致") || text.contains("AXValue 与预期"))
        }
        _ => false,
    }
}

// Do not take the local completion shortcut when the user actually asked for
// a send/submit/Enter action. Negative wording such as “不要发送” is removed
// first; any remaining positive request keeps the model in the control loop.
pub(super) fn explicit_submit_request(goal: &str) -> bool {
    let mut text = goal.to_ascii_lowercase();
    for negative in [
        "不要发送",
        "别发送",
        "不用发送",
        "先不要发送",
        "不能发送",
        "无需发送",
        "不要按回车",
        "别按回车",
        "不用按回车",
        "无需按回车",
        "不要提交",
        "别提交",
        "不用提交",
        "无需提交",
        "do not send",
        "don't send",
        "do not press enter",
        "don't press enter",
    ] {
        text = text.replace(negative, "");
    }
    [
        "发送",
        "发出",
        "提交",
        "按回车",
        "按下回车",
        "敲回车",
        "回车发送",
        "return",
        "enter",
        "send",
        "submit",
    ]
    .iter()
    .any(|keyword| text.contains(keyword))
}

pub(super) fn automatic_delivery_summary(
    goal: &str,
    queries: &[String],
    material: &str,
    delivered: bool,
    readback: bool,
    pending_verification: bool,
    ui_error: Option<&str>,
    explicit_submit: bool,
    block: bool,
) -> Option<String> {
    if !delivered
        || !readback
        || pending_verification
        || ui_error.is_some()
        || explicit_submit
        || block
        || material.trim().is_empty()
    {
        return None;
    }
    let query = queries
        .iter()
        .rev()
        .find(|query| !query.trim().is_empty())
        .map(String::as_str)
        .unwrap_or_else(|| {
            if goal.trim().is_empty() {
                "用户目标"
            } else {
                goal.trim()
            }
        });
    Some(format!(
        "已在浏览器搜索「{}」并读取实际资料，随后将整理内容写入目标输入框；已通过界面读回确认内容完整，尚未发送。",
        short(query)
    ))
}
