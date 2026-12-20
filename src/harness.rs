// Tool-calling agent loop, modelled after a general harness: the model decides
// what to do next, every step is a typed tool call, every observation goes
// back to the model, and the loop ends only when the model finishes or the
// user cancels. Tools are the only way to change the computer state.
use crate::task::Cancel;
use serde_json::{Value, json};

#[derive(Debug, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args: Value,
}

#[derive(Debug, PartialEq)]
pub struct Turn {
    pub content: String,
    pub calls: Vec<Call>,
}

// Reads one chat-completion choice into text plus zero or more tool calls.
pub fn parse_turn(choice: &Value) -> Result<Turn, String> {
    let message = &choice["message"];
    let content = message["content"].as_str().unwrap_or("").trim().to_owned();
    let mut calls = Vec::new();
    if let Some(items) = message["tool_calls"].as_array() {
        for (i, item) in items.iter().enumerate() {
            let name = item["function"]["name"].as_str().unwrap_or("").trim();
            if name.is_empty() {
                continue;
            }
            let raw = &item["function"]["arguments"];
            let args = match raw {
                Value::String(text) if text.trim().is_empty() => json!({}),
                Value::String(text) => {
                    serde_json::from_str(text).map_err(|_| "工具参数不是有效 JSON")?
                }
                Value::Null => json!({}),
                other => other.clone(),
            };
            if !args.is_object() {
                return Err("工具参数必须是 JSON 对象".into());
            }
            let id = item["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("call_{i}"));
            calls.push(Call {
                id,
                name: name.to_owned(),
                args,
            });
        }
    }
    if calls.is_empty() && content.is_empty() {
        if choice["finish_reason"] == "length" {
            return Err("模型回复被截断".into());
        }
        return Err("模型返回了空回复".into());
    }
    Ok(Turn { content, calls })
}

pub const SYSTEM: &str = r#"你是 WaLi，一个直接操作这台 Mac 的智能体。根据用户本轮请求，自己决定调用哪些工具、按什么顺序，看到工具结果后再决定下一步，直到真正完成再回复。
规则：
1. 只能通过工具改变电脑状态；不要声称做过没有调用工具的事，也不要编造搜索结果或文件内容。
2. 用户要在浏览器里看到页面时用 browser_search（打开默认浏览器并在百度搜索关键词）；只是收集资料写文档时用 web_search 和 read_page，不要打扰浏览器。用户同时要求打开浏览器搜索和整理到桌面时，可以先 browser_search，再用 web_search 收集资料。
3. 用户要求整理、总结或保存资料到桌面时：先用 web_search 搜索，必要时 read_page 读取最相关的页面，再用自己的话写成条理清晰的内容，调用 write_desktop_file 保存（title 简短，不含路径和扩展名）。用户提到 MD、Markdown 或 md 文档时，ext 填 "md"，content 写成 Markdown（# 标题、## 小节、列表、来源链接）；否则 ext 填 "txt"。资料够用（通常 1~2 个页面正文或几条可靠摘要）后立即保存并 finish，不要为读更多页面耗尽步数。
3.1 搜索结果与用户要求明显无关时（标题摘要都不相关，或满是游戏/小说等无关站点），说明关键词可能有同音字或口语叫法：换一种写法、加上领域词（如 博客、官网、GitHub）重新 web_search，也可以直接读取已知官网首页；不要根据无关结果写文档。
3.2 read_page 返回页面不可用（如 HTTP 404）时不要重复猜同一网站的相似路径，改读该站首页或搜索结果里的其他链接；连续两次读取失败就根据已有摘要整理并说明来源限制。
4. 打开应用用 open_app，泛指上网浏览器时填「默认浏览器」；不确定本机安装名称时先用 find_apps 查。打开具体网站用 open_url（只支持 http/https）。
5. 需要在应用窗口里操作界面时：用 ui_find / ui_wait 先确认控件存在，再用 ui_click 点击按钮或条目、ui_type 向带名称的输入框写入、ui_check 勾选或取消勾选；需要直接输入到当前已聚焦的输入框（如聊天消息框）用 type_text；提交、发送或快捷键用 key_press（return、tab、escape、cmd+f、cmd+a 等）。每次操作后根据工具返回结果再决定下一步。
5.1 如果应用是自己绘制界面的软件（例如微信、企业微信的聊天窗口），ui_find / ui_click / ui_wait / ui_type 往往什么也找不到。此时立即改用 screen_task：它通过看屏识别画面文字并在当前前台应用里点击、输入、按键，一次完成一小步界面操作。goal 要写成明确的一步目标，比如「点击顶部搜索框并输入 小白」「点击搜索到的联系人小白」「点击底部消息输入框」「输入并发送消息：你好」。screen_task 成功后会返回结果，再决定下一步。微信等聊天软件可以直接先用 screen_task，不必反复 ui_find。
6. 例如给联系人发消息：open_app 打开应用 → 能用控件就用 ui_find/ui_click 搜索或选中联系人 → ui_type 或 type_text 填写消息 → key_press return 或 ui_click「发送」；控件找不到时改用 screen_task 完成界面操作 → 确认结果后 finish。找不到控件或应用时先 find_apps 核对真实名称，仍失败就如实告诉用户。screen_task 需要辅助功能和录屏权限，缺少权限时如实提示用户到电脑权限面板开启，不要自己去系统设置操作。
7. 工具返回错误时根据错误信息换个办法重试；仍无法完成就如实说明原因或向用户提问。不要尝试在「系统设置」、访达的授权目录、终端或钥匙串里操作来“解决”权限问题，这些应用被护栏保护；如果界面工具提示需要开启或重启辅助功能权限，直接告诉用户点 WaLi 权限面板里的「一键授权」或「重启应用」，不要把时间花在系统设置里。
8. 完成后必须调用 finish，summary 用一两句中文说明实际结果（打开的应用或网页、发出的消息或保存的文件名等）。
9. 如果用户只是在提问、闲聊或缺少必要信息，不调用其他工具，直接调用 finish 回答或询问。
10. 执行期间用户的补充若是附和声或语气词（嗯、好的、谢谢之类），不要改变目标，也不要重复询问；若是改口、更正或新增事项，按新要求调整并在 finish 中说明最终结果。"#;

// OpenAI-style function schemas offered to the model on every step.
pub fn schemas() -> Value {
    let func = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "type": "function",
            "function": {
                "name": name,
                "description": description,
                "parameters": {
                    "type": "object",
                    "properties": properties,
                    "required": required,
                    "additionalProperties": false
                }
            }
        })
    };
    json!([
        func(
            "open_app",
            "启动或激活一个已安装的应用。name 填应用名称，默认浏览器填「默认浏览器」。",
            json!({"name": {"type": "string", "description": "应用名称"}}),
            &["name"]
        ),
        func(
            "browser_search",
            "在默认浏览器中打开百度搜索页面，让用户直接看到搜索结果。",
            json!({"query": {"type": "string", "description": "搜索关键词"}}),
            &["query"]
        ),
        func(
            "open_url",
            "在默认浏览器打开一个 http 或 https 网址。",
            json!({"url": {"type": "string", "description": "完整网址"}}),
            &["url"]
        ),
        func(
            "web_search",
            "联网搜索资料（不打开浏览器），返回若干条标题、链接和摘要。写文档前用它收集信息。",
            json!({"query": {"type": "string", "description": "搜索关键词"}}),
            &["query"]
        ),
        func(
            "read_page",
            "读取一个网页的正文文字（最多约 1200 字）。",
            json!({"url": {"type": "string", "description": "搜索结果里的链接"}}),
            &["url"]
        ),
        func(
            "write_desktop_file",
            "在用户桌面新建 .txt 或 .md 文件写入 content，并用文本编辑打开；不会覆盖已有文件。用户要求 MD/Markdown 文档时 ext 填 md。",
            json!({
                "title": {"type": "string", "description": "简短文件名，不含路径和扩展名"},
                "content": {"type": "string", "description": "完整正文"},
                "ext": {"type": "string", "enum": ["txt", "md"], "description": "文件格式：md 或 txt，默认 txt"}
            }),
            &["title", "content"]
        ),
        func(
            "find_apps",
            "按关键词查找本机已安装应用的实际名称，用来纠正口语化应用名。",
            json!({"keyword": {"type": "string", "description": "应用名或其中几个字"}}),
            &["keyword"]
        ),
        func(
            "ui_find",
            "在当前前台应用的窗口里按标准控件名称/描述/占位文字查找目标（只定位不操作）。",
            json!({"label": {"type": "string", "description": "控件或文字名称"}}),
            &["label"]
        ),
        func(
            "ui_click",
            "在当前前台应用里按名称查找并点击按钮、链接或条目。",
            json!({"label": {"type": "string", "description": "按钮/条目名称"}}),
            &["label"]
        ),
        func(
            "ui_wait",
            "在当前前台应用中等待某个控件或文字出现（最多约 12 秒）。",
            json!({"label": {"type": "string", "description": "控件或文字名称"}}),
            &["label"]
        ),
        func(
            "ui_type",
            "向当前前台应用中指定名称的单行输入框写入文字并读回核对。",
            json!({
                "label": {"type": "string", "description": "输入框名称、描述或占位文字"},
                "text": {"type": "string", "description": "要写入的文字"}
            }),
            &["label", "text"]
        ),
        func(
            "ui_check",
            "勾选或取消勾选当前前台应用中的复选框。",
            json!({
                "label": {"type": "string", "description": "复选框名称"},
                "checked": {"type": "boolean", "description": "true 勾选，false 取消勾选"}
            }),
            &["label", "checked"]
        ),
        func(
            "type_text",
            "替换当前已聚焦的可编辑文本框或文本区域的内容（例如聊天窗口的消息输入框）。",
            json!({"text": {"type": "string", "description": "完整文本，最多 500 字"}}),
            &["text"]
        ),
        func(
            "key_press",
            "向当前前台应用发送一次按键或快捷键，如 return、tab、escape、cmd+a、cmd+f。",
            json!({"key": {"type": "string", "description": "按键名或组合键"}}),
            &["key"]
        ),
        func(
            "screen_task",
            "看屏操作：识别当前前台应用的屏幕画面，并在其中点击、输入、按键完成一小步界面操作。适用于微信等自绘界面、ui_* 找不到控件的应用。",
            json!({
                "goal": {"type": "string", "description": "这一小步要完成的界面目标，例如：点击顶部搜索框并输入 小白"},
                "image": {"type": "boolean", "description": "是否改用图片看图操作（默认 false，用屏幕文字）"}
            }),
            &["goal"]
        ),
        func(
            "finish",
            "任务完成或需要回答/追问用户时调用，结束本轮。",
            json!({"summary": {"type": "string", "description": "给用户的简洁中文回复"}}),
            &["summary"]
        ),
    ])
}

pub trait Brain {
    fn turn(&mut self, messages: &[Value], tools: &Value) -> Result<Turn, String>;
}

pub trait Tools {
    fn call(&mut self, name: &str, args: &Value, cancel: &Cancel) -> Result<String, String>;
}

pub const MAX_STEPS: usize = 18;
const OBSERVATION_LIMIT: usize = 6000;

// A goal that explicitly asks for a file on the desktop must not end with a
// summary alone: if the model calls finish before writing anything, nudge it
// once to continue instead of silently dropping the user's intent.
fn needs_desktop_file(goal: &str) -> bool {
    goal.contains("桌面")
        && ![
            "文件夹",
            "快捷方式",
            "不要放到",
            "不要放在",
            "不要存到",
            "不要创建",
        ]
        .iter()
        .any(|w| goal.contains(w))
        && [
            "整理", "资料", "内容", "总结", "报告", "文档", "笔记", "搜索", "结果", "文章", "md",
            "txt", "markdown", "文本",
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

fn short(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= 90 {
        return text.to_owned();
    }
    let head: String = text.chars().take(90).collect();
    format!("{head}…")
}

pub fn run<B: Brain, T: Tools>(
    brain: &mut B,
    tools: &mut T,
    goal: &str,
    context: Option<&str>,
    cancel: &Cancel,
    inbox: &mut dyn FnMut() -> Option<String>,
    log: &mut dyn FnMut(&str, &str),
) -> Result<String, String> {
    let mut messages = vec![json!({"role": "system", "content": SYSTEM})];
    if let Some(context) = context.filter(|c| !c.trim().is_empty()) {
        messages.push(json!({
            "role": "system",
            "content": format!("最近的对话和任务记录（用于理解指代和延续上一轮，不要重复已完成的步骤）：\n{context}")
        }));
    }
    messages.push(json!({"role": "user", "content": goal}));
    let tools_schema = schemas();
    let require_file = needs_desktop_file(goal);
    let lower = goal.to_ascii_lowercase();
    let markdown = require_file
        && (lower.contains("markdown")
            || lower
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|w| w == "md"));
    let missing = "未收到桌面文件保存成功的回执，任务未完成";
    let mut wrote_file = false;
    let mut nudged = false;
    for _ in 0..MAX_STEPS {
        cancel.check()?;
        // Messages the user sent while the agent was working are claimed
        // between steps, never by killing the running task.
        while let Some(extra) = inbox() {
            if extra.trim().is_empty() {
                continue;
            }
            log("智能体 · 补充", &short(&extra));
            messages.push(json!({
                "role": "user",
                "content": format!("用户在你执行期间补充说：{extra}（不要放弃原本的目标，先判断这句话是补充、纠正还是闲聊）")
            }));
        }
        let mut turn = brain.turn(&messages, &tools_schema)?;
        cancel.check()?;
        if turn.calls.is_empty() && require_file && !wrote_file {
            if nudged {
                return Err(missing.into());
            }
            nudged = true;
            log("智能体 · 提醒", "尚未保存桌面文件，继续完成");
            messages.push(json!({"role":"assistant","content":turn.content}));
            messages.push(json!({"role":"user","content":"尚未收到桌面文件保存回执。若资料充分，请调用 write_desktop_file 完成原任务。若无法完成，请说明原因，不要声称已保存。"}));
            continue;
        }
        if turn.calls.is_empty() {
            return Ok(turn.content);
        }
        if markdown {
            for call in &mut turn.calls {
                if call.name == "write_desktop_file" {
                    call.args["ext"] = json!("md");
                }
            }
        }
        let calls: Vec<Value> = turn
            .calls
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "type": "function",
                    "function": {"name": c.name, "arguments": c.args.to_string()}
                })
            })
            .collect();
        let mut assistant = json!({"role": "assistant", "tool_calls": calls});
        if !turn.content.is_empty() {
            assistant["content"] = json!(turn.content);
        }
        messages.push(assistant);
        for call in &turn.calls {
            cancel.check()?;
            if call.name == "finish" {
                if require_file && !wrote_file {
                    if nudged {
                        return Err(missing.into());
                    }
                    nudged = true;
                    log("智能体 · 提醒", "尚未保存桌面文件，继续完成");
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "content": "还没有调用 write_desktop_file 保存文件，用户要求把内容存到桌面。不要现在结束：根据已收集的资料调用 write_desktop_file 写出文件（用户要 MD 时 ext 用 md），成功后再调用 finish。"
                    }));
                    continue;
                }
                let summary = call.args["summary"]
                    .as_str()
                    .or_else(|| call.args["answer"].as_str())
                    .unwrap_or("")
                    .trim();
                if summary.is_empty() {
                    return Err("回复为空".into());
                }
                return Ok(summary.to_owned());
            }
            log(
                "智能体 · 调用",
                &format!("{} {}", call.name, short(&call.args.to_string())),
            );
            let outcome = tools.call(&call.name, &call.args, cancel);
            if call.name == "write_desktop_file" && outcome.is_ok() {
                wrote_file = true;
            }
            let observation = match outcome {
                Ok(text) => text,
                Err(e) if e == "已取消" => return Err(e),
                Err(e) => format!("工具执行失败：{e}"),
            };
            let observation = if observation.chars().count() > OBSERVATION_LIMIT {
                let mut cut: String = observation.chars().take(OBSERVATION_LIMIT).collect();
                cut.push_str("…（内容过长已截断）");
                cut
            } else {
                observation
            };
            log("智能体 · 结果", &short(&observation));
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call.id,
                "content": observation
            }));
        }
    }
    Err(format!("任务超过 {MAX_STEPS} 步仍未完成，已停止"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Script(VecDeque<Turn>);
    impl Brain for Script {
        fn turn(&mut self, messages: &[Value], tools: &Value) -> Result<Turn, String> {
            // Every step must offer tools and carry earlier observations.
            assert!(tools.as_array().is_some_and(|t| t.len() >= 6));
            if messages.len() > 3 {
                assert!(
                    messages.iter().any(|m| m["role"] == "tool"
                        && m["content"].as_str().unwrap_or("").contains("观察"))
                );
            }
            self.0.pop_front().ok_or_else(|| "脚本耗尽".into())
        }
    }

    struct Fake {
        calls: Vec<String>,
    }
    impl Tools for Fake {
        fn call(&mut self, name: &str, args: &Value, _: &Cancel) -> Result<String, String> {
            assert!(!args.is_null());
            self.calls.push(name.into());
            match name {
                "web_search" => Ok("观察：一条结果".into()),
                "write_desktop_file" => Ok("已保存".into()),
                "open_app" => Err("找不到应用".into()),
                other => Err(format!("未知工具 {other}")),
            }
        }
    }

    fn call(id: &str, name: &str, args: Value) -> Call {
        Call {
            id: id.into(),
            name: name.into(),
            args,
        }
    }

    #[test]
    fn offers_screen_task_for_custom_drawn_apps() {
        let tools = schemas();
        let names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .collect();
        assert!(names.contains(&"screen_task"));
        assert!(SYSTEM.contains("screen_task"));
    }

    #[test]
    fn parses_text_and_tool_calls() {
        let choice = json!({"message":{"content":null,"tool_calls":[
            {"id":"a","function":{"name":"web_search","arguments":"{\"query\":\"天气\"}"}},
            {"function":{"name":"finish","arguments":""}}
        ]},"finish_reason":"tool_calls"});
        let turn = parse_turn(&choice).unwrap();
        assert_eq!(turn.calls.len(), 2);
        assert_eq!(turn.calls[0].args["query"], "天气");
        assert_eq!(turn.calls[1].args, json!({}));
        assert!(parse_turn(&json!({"message":{"content":""}})).is_err());
        assert!(
            parse_turn(
                &json!({"message":{"tool_calls":[{"function":{"name":"x","arguments":"no"}}]}})
            )
            .is_err()
        );
    }

    #[test]
    fn loops_with_observations_until_finish() {
        let mut brain = Script(VecDeque::from(vec![
            Turn {
                content: String::new(),
                calls: vec![call("1", "web_search", json!({"query": "小福哥 资料"}))],
            },
            Turn {
                content: String::new(),
                calls: vec![
                    call("2", "open_app", json!({"name": "不存在的应用"})),
                    call(
                        "3",
                        "write_desktop_file",
                        json!({"title": "资料", "content": "正文"}),
                    ),
                ],
            },
            Turn {
                content: String::new(),
                calls: vec![call(
                    "4",
                    "finish",
                    json!({"summary": "已整理并保存到桌面"}),
                )],
            },
        ]));
        let mut tools = Fake { calls: vec![] };
        let mut lines = vec![];
        let answer = run(
            &mut brain,
            &mut tools,
            "搜索小福哥资料整理到桌面",
            Some("用户：你好\n结果：问候"),
            &Cancel::default(),
            &mut || None,
            &mut |k, d| lines.push(format!("{k}：{d}")),
        )
        .unwrap();
        assert_eq!(answer, "已整理并保存到桌面");
        assert_eq!(
            tools.calls,
            ["web_search", "open_app", "write_desktop_file"]
        );
        assert!(lines.iter().any(|l| l.contains("智能体 · 调用")));
        assert!(lines.iter().any(|l| l.contains("工具执行失败")));
    }

    #[test]
    fn inbox_message_reaches_next_step_without_cancelling() {
        struct Once {
            step: usize,
        }
        impl Brain for Once {
            fn turn(&mut self, messages: &[Value], _: &Value) -> Result<Turn, String> {
                self.step += 1;
                if self.step == 1 {
                    return Ok(Turn {
                        content: String::new(),
                        calls: vec![call("1", "web_search", json!({"query": "天气"}))],
                    });
                }
                // The queued utterance arrives as a user message, original goal stays.
                assert!(messages.iter().any(|m| {
                    m["role"] == "user"
                        && m["content"]
                            .as_str()
                            .unwrap_or("")
                            .contains("补充说：等一下")
                }));
                assert!(
                    messages
                        .iter()
                        .any(|m| m["content"] == "搜索天气整理到桌面")
                );
                Ok(Turn {
                    content: String::new(),
                    calls: vec![
                        call(
                            "2",
                            "write_desktop_file",
                            json!({"title":"天气","content":"天气资料"}),
                        ),
                        call("3", "finish", json!({"summary": "已整理"})),
                    ],
                })
            }
        }
        let mut brain = Once { step: 0 };
        let mut tools = Fake { calls: vec![] };
        let mut queued = Some("等一下".to_owned());
        let answer = run(
            &mut brain,
            &mut tools,
            "搜索天气整理到桌面",
            None,
            &Cancel::default(),
            &mut || queued.take(),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(answer, "已整理");
    }

    #[test]
    fn desktop_delivery_requires_a_receipt() {
        let goal = "打开百度，搜索小傅哥，把搜索内容，整理后放到电脑桌面 md";
        assert!(!needs_desktop_file("打开桌面上的 md 文件"));
        assert!(!needs_desktop_file("在桌面新建资料文件夹"));
        assert!(!needs_desktop_file("搜索资料，不要保存到桌面"));
        let search = || Turn {
            content: String::new(),
            calls: vec![call("s", "web_search", json!({"query":"小傅哥"}))],
        };
        let finish = || Turn {
            content: String::new(),
            calls: vec![call("f", "finish", json!({"summary":"已保存"}))],
        };
        let plain = || Turn {
            content: "已保存".into(),
            calls: vec![],
        };
        for turns in [
            vec![search(), plain(), finish()],
            vec![search(), finish(), plain()],
            vec![search(), finish(), finish()],
        ] {
            let mut brain = Script(turns.into());
            let mut tools = Fake { calls: vec![] };
            let err = run(
                &mut brain,
                &mut tools,
                goal,
                None,
                &Cancel::default(),
                &mut || None,
                &mut |_, _| {},
            )
            .unwrap_err();
            assert!(err.contains("未完成"));
        }
        let write = Turn {
            content: String::new(),
            calls: vec![call(
                "w",
                "write_desktop_file",
                json!({"title":"资料","content":"正文","ext":"txt"}),
            )],
        };
        let mut brain = Script(vec![search(), plain(), write, finish()].into());
        let mut tools = Fake { calls: vec![] };
        let mut logged = false;
        let result = run(
            &mut brain,
            &mut tools,
            goal,
            None,
            &Cancel::default(),
            &mut || None,
            &mut |_, detail| {
                if detail.starts_with("write_desktop_file ") {
                    logged = detail.contains(r#""ext":"md""#);
                }
            },
        );
        assert!(result.is_ok() && logged);
        assert_eq!(tools.calls, ["web_search", "write_desktop_file"]);
    }

    #[test]
    fn plain_answer_and_cancellation() {
        let mut brain = Script(VecDeque::from(vec![Turn {
            content: "你好，有什么可以帮你？".into(),
            calls: vec![],
        }]));
        let mut tools = Fake { calls: vec![] };
        let text = run(
            &mut brain,
            &mut tools,
            "你好",
            None,
            &Cancel::default(),
            &mut || None,
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(text, "你好，有什么可以帮你？");
        let cancel = Cancel::default();
        cancel.stop();
        assert!(
            run(
                &mut brain,
                &mut tools,
                "再说一次",
                None,
                &cancel,
                &mut || None,
                &mut |_, _| {}
            )
            .is_err()
        );
    }
}
