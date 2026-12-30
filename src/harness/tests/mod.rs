// [INPUT]: 脚本化模型和工具回执。
// [OUTPUT]: 提供共享测试场景并验证运行循环。
// [POS]: 由 harness/mod.rs 引入，仅供测试使用。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

fn run<B: Brain, T: Tools>(
    brain: &mut B,
    tools: &mut T,
    goal: &str,
    context: Option<&str>,
    cancel: &Cancel,
    inbox: &mut dyn FnMut() -> Option<String>,
    log: &mut dyn FnMut(&str, &str),
) -> Result<String, String> {
    let answer = run_report(brain, tools, goal, context, cancel, inbox, log)?;
    match answer.outcome {
        TaskOutcome::Completed | TaskOutcome::Partial => Ok(answer.text),
        TaskOutcome::NeedsReview => Err(answer.text),
        other => unreachable!("harness only produces completed, partial or needs-review: {other:?}"),
    }
}

#[test]
fn desktop_closeout_distinguishes_partial_and_unverified_actions() {
    let evidence = "页面核实的资料：中文开发教程包含 Java 与架构设计示例。";
    let partial = finish_partial_or_error("表格未保存", evidence, &[], None, false).unwrap();
    assert_eq!(partial.outcome, TaskOutcome::Partial);
    assert!(partial.text.contains(evidence));
    let unresolved = finish_partial_or_error("保存结果未知", evidence, &[], None, true).unwrap();
    assert_eq!(unresolved.outcome, TaskOutcome::NeedsReview);
    assert!(unresolved.text.contains(evidence));
}

#[test]
fn old_control_scans_are_compacted_without_discarding_results() {
    let view =
        |label: &str| json!({"应用":"Calculator","弹窗":false,"部分列表":false,"控件":[{"名称":label}]}).to_string();
    let mut messages = vec![
        json!({"role":"user","content":"计算并读取结果"}),
        json!({"role":"tool","tool_call_id":"1","content":format!("已提交按键\n窗口观察：{}\n按键后文字观察：176716", view("old"))}),
        json!({"role":"tool","tool_call_id":"2","content":"已读取当前目标窗口文字\n窗口观察：网页正文 123"}),
        json!({"role":"tool","tool_call_id":"3","content":format!("已观察\n窗口观察：{}",view("previous"))}),
        json!({"role":"tool","tool_call_id":"4","content":format!("已观察\n窗口观察：{}",view("current"))}),
    ];
    let original = messages.clone();
    compact_control_history(&mut messages);
    assert_eq!(messages[0], original[0]);
    assert_eq!(messages[2..], original[2..]);
    assert_eq!(messages[1]["tool_call_id"], "1");
    let history = messages[1]["content"].as_str().unwrap();
    assert!(history.contains("已提交按键") && history.contains("176716") && history.contains("已过期"));
    assert!(!history.contains("old"));
    let compacted = messages.clone();
    compact_control_history(&mut messages);
    assert_eq!(messages, compacted);
}

#[test]
fn old_text_reads_are_compacted_recent_two_stay_verbatim() {
    let body = |seed: &str| {
        std::iter::repeat_n(format!("第{seed}段页面正文内容"), 60)
            .collect::<Vec<_>>()
            .join("")
    };
    let ocr = |seed: &str| {
        format!(
            "已读取当前目标窗口文字\n窗口观察：以下是当前窗口的 OCR 文字。\n{}",
            body(seed)
        )
    };
    let mut messages = vec![
        json!({"role":"user","content":"读屏并回答"}),
        json!({"role":"tool","tool_call_id":"1","content":ocr("a")}),
        json!({"role":"tool","tool_call_id":"2","content":ocr("b")}),
        json!({"role":"tool","tool_call_id":"3","content":ocr("c")}),
        json!({"role":"tool","tool_call_id":"4","content":ocr("d")}),
    ];
    compact_text_read_history(&mut messages);
    assert_eq!(messages[4]["content"], json!(ocr("d")));
    assert_eq!(messages[3]["content"], json!(ocr("c")));
    let old = messages[1..3]
        .iter()
        .map(|m| m["content"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(old.iter().all(|text| text.contains("已读取当前目标窗口文字")));
    assert!(old.iter().all(|text| text.contains("旧文字观察已压缩")));
    assert!(
        old.iter()
            .all(|text| text.contains("第a段页面正文内容") || text.contains("第b段页面正文内容"))
    );
    // Compaction is idempotent: the digest is below the retention threshold.
    let once = messages.clone();
    compact_text_read_history(&mut messages);
    assert_eq!(messages, once);
}

#[test]
fn short_reads_and_control_snapshots_never_get_text_compacted() {
    let view = json!({"应用":"Calculator","弹窗":false,"部分列表":false,"控件":[{"名称":"结果"}]}).to_string();
    let short = "已读取当前目标窗口文字\n窗口观察：以下是当前网页的可访问文字。\n正文很短";
    let mut messages = vec![
        json!({"role":"tool","tool_call_id":"1","content":short}),
        json!({"role":"tool","tool_call_id":"2","content":format!("已观察\n窗口观察：{view}")}),
        json!({"role":"tool","tool_call_id":"3","content":"已读取当前目标窗口文字\n窗口观察：网页正文 123"}),
    ];
    let original = messages.clone();
    compact_text_read_history(&mut messages);
    assert_eq!(messages, original);
}

#[test]
fn browser_evidence_tracks_current_navigation_without_empty_read_erasure() {
    assert!(!next_browser_evidence(false, "browser_search", true, false));
    assert!(!next_browser_evidence(true, "browser_search", true, false));
    assert!(next_browser_evidence(false, "browser_search", true, true));
    assert!(next_browser_evidence(true, "browser_search", false, false));
    assert!(next_browser_evidence(true, "screen_read", true, false));
    assert!(next_browser_evidence(true, "ui_scroll", true, false));
    assert!(next_browser_evidence(false, "screen_read", true, true));
    assert!(next_browser_evidence(false, "ui_scroll", true, true));
    assert!(next_browser_evidence(true, "screen_read", false, false));
    assert!(next_browser_evidence(true, "ui_scroll", false, false));
    assert!(next_browser_evidence(true, "ui_inspect", true, false));
}

use std::collections::VecDeque;

struct Script(VecDeque<Turn>);
impl Brain for Script {
    fn turn(&mut self, messages: &[Value], tools: &Value) -> Result<Turn, String> {
        // Every step must offer tools and carry earlier observations.
        assert!(tools.as_array().is_some_and(|t| t.len() >= 6));
        if messages.len() > 3 {
            assert!(
                messages
                    .iter()
                    .any(|m| m["role"] == "tool" && m["content"].as_str().unwrap_or("").contains("观察"))
            );
        }
        self.0.pop_front().ok_or_else(|| "脚本耗尽".into())
    }
}

struct Fake {
    calls: Vec<String>,
}

#[test]
fn spoken_search_to_office_uses_only_current_evidence() {
    use crate::services::research::{conversion_tool, search_answer};
    const SEARCH: &str = "打开电脑浏览器，搜索一下技术 up 主小富哥的编程资料信息。";
    const NEXT: &str = "把这个搜索结果的内容整理到一份 PPT 里。";
    const BODY: &str = "技术 up 主小富哥的编程资料信息：测试站示例课程包括事务隔离、索引原理和并发控制。";
    struct Steps(Vec<String>);
    impl Tools for Steps {
        fn call(&mut self, name: &str, args: &Value, cancel: &Cancel) -> Result<String, String> {
            self.0.push(name.into());
            match name {
                "browser_search" | "screen_read" => Ok(format!(
                    "{}\n窗口观察：以下是当前网页正文\n{BODY}",
                    crate::native::BROWSER_SEARCH_READ_MARKER
                )),
                crate::documents::presentation::TOOL => {
                    let dir = std::env::temp_dir().join(format!("wali-material-{}", std::process::id()));
                    std::fs::create_dir_all(&dir).unwrap();
                    let lease = cancel.begin_action()?;
                    let (file, pages) = crate::documents::presentation::create_for_action(args, &dir, cancel, lease)?;
                    cancel.finish_action(lease, crate::desktop::coordinator::ActionOutcome::Succeeded)?;
                    let data = crate::documents::presentation::reopen(&file)?;
                    assert_eq!(pages, 1);
                    assert_eq!(data.bullets[0], ["事务隔离", "索引原理"]);
                    std::fs::remove_file(file).unwrap();
                    let _ = std::fs::remove_dir(dir);
                    Ok("已核对测试文稿".into())
                }
                crate::documents::word::TOOL | crate::documents::workbook::TABLE_TOOL => Ok("已核对测试文件".into()),
                _ => panic!("unexpected dispatch: {name}"),
            }
        }
    }
    struct Planner(&'static str, bool);
    impl Brain for Planner {
        fn turn(&mut self, messages: &[Value], tools: &Value) -> Result<Turn, String> {
            let context = json!(messages).to_string();
            assert!(context.contains("事务隔离"));
            if self.0 == "finish" {
                return Ok(finish_turn("answer", "查到了测试课程。"));
            }
            assert!(!context.contains("历史文件.txt"));
            assert_eq!(tools.as_array().unwrap().len(), 1);
            assert_eq!(tools[0]["function"]["name"], self.0);
            if !self.1 {
                self.1 = true;
                return Ok(write_turn("stale", "read_file", json!({"path":"/tmp/unrelated.txt"})));
            }
            Ok(write_turn(
                "file",
                self.0,
                json!({"title":"课程测试","slides":[
                    {"title":"数据库基础","bollets":["事务隔离","索引原理"]}
                ]}),
            ))
        }
    }
    let mut tools = Steps(vec![]);
    let mode = search_answer(SEARCH).unwrap();
    let first = run_report_with_browser_answer(
        &mut Planner("finish", false),
        &mut tools,
        SEARCH,
        None,
        Some(&mode),
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    let mut session = crate::conversation::session::Session::default();
    session.remember(
        SEARCH,
        &format!("{}{}", TaskOutcome::Completed.record_prefix(), first.text),
    );
    session.remember_search(first.source.unwrap());
    session.enqueue(NEXT.into(), NEXT.into());
    assert_eq!(session.next_queued().unwrap().1, NEXT);
    for goal in [NEXT, "把刚才的搜索结果整理成 Word", "把这些资料整理到一份 Excel 里"] {
        let tool = conversion_tool(goal).unwrap();
        let output = run_report_with_browser_answer(
            &mut Planner(tool, false),
            &mut tools,
            goal,
            Some("历史文件.txt"),
            None,
            session.search_source().as_ref(),
            &Cancel::default(),
            &mut || None,
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(output.outcome, TaskOutcome::Completed);
    }
    assert_eq!(
        tools.0,
        [
            "browser_search",
            crate::documents::presentation::TOOL,
            crate::documents::word::TOOL,
            crate::documents::workbook::TABLE_TOOL
        ]
    );
    session.remember(SEARCH, "[桌面任务] 计划：百度；结果：已向浏览器提交百度搜索");
    let pending = session.search_source().unwrap();
    assert!(pending.body.is_empty());
    run_report_with_browser_answer(
        &mut Planner(crate::documents::presentation::TOOL, true),
        &mut tools,
        NEXT,
        None,
        None,
        Some(&pending),
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(&tools.0[4..], ["screen_read", crate::documents::presentation::TOOL]);
    let stale = crate::services::research::SearchMaterial {
        query: "另一个主题".into(),
        ..pending
    };
    let err = run_report_with_browser_answer(
        &mut Planner(crate::documents::presentation::TOOL, true),
        &mut tools,
        NEXT,
        None,
        None,
        Some(&stale),
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(err.contains("不匹配"));
    assert_eq!(&tools.0[6..], ["screen_read"]);
    session.remember(SEARCH, "[桌面任务] 已中断，尚未完成");
    assert!(session.search_source().is_none());
    session.reset();
    assert!(session.search_source().is_none());
}

#[test]
fn weather_lookup_and_follow_up_deliver_read_results_without_reopening() {
    const QUESTION: &str = "打开电脑浏览器，搜索一下今天的天气是多少温度，告诉我。";
    const FOLLOW_UP: &str = "把温度信息告诉我。";

    struct Page(Vec<String>);
    impl Tools for Page {
        fn call(&mut self, name: &str, args: &Value, _: &Cancel) -> Result<String, String> {
            self.0.push(name.into());
            match name {
                "browser_search" => assert_eq!(args["query"], "今天的天气是多少温度"),
                "screen_read" => assert_eq!(args["content_only"], true),
                _ => panic!("unexpected tool {name}"),
            }
            Ok(format!(
                "{}\n窗口观察：以下是当前网页正文\n示例市 今天 23°C，14:00",
                crate::native::BROWSER_SEARCH_READ_MARKER
            ))
        }
    }

    struct Reporter;
    impl Brain for Reporter {
        fn turn(&mut self, messages: &[Value], tools: &Value) -> Result<Turn, String> {
            assert_eq!(tools.as_array().unwrap().len(), 2);
            assert!(
                messages
                    .iter()
                    .any(|message| message["role"] == "tool"
                        && message["content"].as_str().unwrap().contains("今天 23°C"))
            );
            Ok(finish_turn("answer", "示例市今天 14:00 为 23°C。"))
        }
    }

    let first = crate::services::research::search_answer(QUESTION).unwrap();
    let recent = vec![(QUESTION.into(), "已向浏览器提交百度搜索".into())];
    let second = crate::services::research::search_answer_follow_up(FOLLOW_UP, &recent).unwrap();
    assert_eq!(
        crate::services::research::search_answer("搜索一下今天多少度"),
        Some(crate::services::research::BrowserAnswer::Search {
            browser: crate::desktop::navigation::DEFAULT_BROWSER,
            query: "今天多少度".into(),
        })
    );
    let mut repeated = recent.clone();
    repeated.push((FOLLOW_UP.into(), "示例市今天 14:00 为 23°C。".into()));
    assert_eq!(
        crate::services::research::search_answer_follow_up("具体多少度？", &repeated),
        Some(second.clone())
    );
    assert!(crate::services::research::search_answer_follow_up("把密码告诉我", &recent).is_none());
    assert!(crate::services::research::search_answer("打开 Chrome 搜索技术 up 主，小富哥。").is_some());
    let mut page = Page(vec![]);
    for (goal, mode) in [(QUESTION, first), (FOLLOW_UP, second)] {
        let answer = run_report_with_browser_answer(
            &mut Reporter,
            &mut page,
            goal,
            None,
            Some(&mode),
            None,
            &Cancel::default(),
            &mut || None,
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(answer.outcome, TaskOutcome::Completed);
        assert!(answer.text.contains("23°C"));
    }
    assert_eq!(page.0, ["browser_search", "screen_read"]);

    struct Unreadable;
    impl Tools for Unreadable {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            assert_eq!(name, "browser_search");
            Ok("已打开搜索页面".into())
        }
    }
    struct PrematureCompletion;
    impl Brain for PrematureCompletion {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            Ok(finish_turn("premature", "已完成搜索"))
        }
    }
    let mode = crate::services::research::search_answer(QUESTION).unwrap();
    let error = run_report_with_browser_answer(
        &mut PrematureCompletion,
        &mut Unreadable,
        QUESTION,
        None,
        Some(&mode),
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(error.contains("尚未读取搜索结果"));
}

#[test]
fn powerpoint_delivery_does_not_require_a_startup_window() {
    struct PowerPointTools(Vec<String>);
    impl Tools for PowerPointTools {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.0.push(name.into());
            match name {
                crate::documents::presentation::TOOL => Ok("PowerPoint 已保存并核对：英语.pptx（2 页）".into()),
                _ => panic!("unexpected tool {name}"),
            }
        }
    }
    struct Planner(usize);
    impl Brain for Planner {
        fn turn(&mut self, messages: &[Value], tools: &Value) -> Result<Turn, String> {
            let names = tools.as_array().unwrap();
            assert!(
                names
                    .iter()
                    .any(|tool| tool["function"]["name"] == crate::documents::presentation::TOOL)
            );
            assert!(names.iter().any(|tool| tool["function"]["name"] == "ui_click"));
            assert!(messages.iter().all(|m| m["tool_call_id"] != "local_open_powerpoint"));
            self.0 += 1;
            Ok(if self.0 == 1 {
                write_turn(
                    "deck",
                    crate::documents::presentation::TOOL,
                    json!({"title":"英语","slides":[{"title":"打招呼","bullets":["Hello"]}]}),
                )
            } else {
                finish_turn("done", "PowerPoint 已保存并核对：英语.pptx（2 页）")
            })
        }
    }
    let mut tools = PowerPointTools(vec![]);
    let answer = run_report(
        &mut Planner(0),
        &mut tools,
        "打开ppt，做个新的宣传java的技术的页面。",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(answer.outcome, TaskOutcome::Completed);
    assert!(answer.text.contains("英语.pptx"));
    assert_eq!(tools.0, [crate::documents::presentation::TOOL]);
}

#[test]
fn approval_gate_stops_the_turn_as_waiting_for_the_user() {
    struct Gate(u32);
    impl Tools for Gate {
        fn call(&mut self, _: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.0 += 1;
            let request = crate::desktop::approval::Request {
                tool: "ui_click".into(),
                key: "ui_click|{}".into(),
                action: "点击按钮「恢复」".into(),
                target: "「Microsoft Excel」".into(),
                content: "控件「恢复」".into(),
                scope: "仅这一次动作".into(),
            };
            Err(request.message())
        }
    }
    struct Once(u32);
    impl Brain for Once {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            assert_eq!(self.0, 1, "model must not be asked to try another way");
            Ok(Turn {
                content: String::new(),
                continuation: None,
                calls: vec![call("1", "ui_click", json!({"label":"恢复"}))],
            })
        }
    }
    let mut brain = Once(0);
    let mut tools = Gate(0);
    let answer = run_report(
        &mut brain,
        &mut tools,
        "恢复文档",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(answer.outcome, TaskOutcome::WaitingForUser);
    assert!(answer.text.contains("需要你确认"), "{}", answer.text);
    assert!(answer.text.contains("目标："), "{}", answer.text);
    assert!(answer.text.contains("Microsoft Excel"), "{}", answer.text);
    assert!(!answer.text.contains(crate::desktop::approval::MARKER));
    assert_eq!(tools.0, 1);
    assert_eq!(brain.0, 1);
}

#[test]
fn successful_inspections_do_not_reset_failed_mutation_streak() {
    struct FailingUi {
        mutations: usize,
    }
    impl Tools for FailingUi {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            if name == "ui_inspect" {
                return Ok("窗口观察：当前窗口".into());
            }
            self.mutations += 1;
            Err("操作目标无法核实".into())
        }
    }
    struct Steps(usize);
    impl Brain for Steps {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            let call = if self.0.is_multiple_of(2) {
                call(
                    &self.0.to_string(),
                    "ui_click",
                    json!({"label":format!("尝试{}",self.0)}),
                )
            } else {
                call(&self.0.to_string(), "ui_inspect", json!({}))
            };
            Ok(Turn {
                content: String::new(),
                continuation: None,
                calls: vec![call],
            })
        }
    }
    let mut brain = Steps(0);
    let mut tools = FailingUi { mutations: 0 };
    let error = run(
        &mut brain,
        &mut tools,
        "点击目标界面",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(error.contains("连续界面操作无法完成"));
    assert_eq!(tools.mutations, 4);
    assert_eq!(brain.0, 8);
}
impl Tools for Fake {
    fn call(&mut self, name: &str, args: &Value, _: &Cancel) -> Result<String, String> {
        assert!(!args.is_null());
        self.calls.push(name.into());
        match name {
            "web_search" => Ok("观察：一条结果".into()),
            "browser_search" => Ok(format!(
                "{}\n窗口观察：以下是当前网页的可访问文字。\n编程语言技术指标和生态环境进展\n已在默认浏览器打开百度搜索页",
                crate::native::BROWSER_SEARCH_READ_MARKER
            )),
            "screen_read" => Ok(format!(
                "{}\n窗口观察：以下是当前网页的可访问文字。\n编程语言技术指标和生态环境进展",
                crate::native::BROWSER_SEARCH_READ_MARKER
            )),
            "write_desktop_file" => Ok("已保存".into()),
            crate::documents::workbook::TOOL => Ok("已核对工作簿".into()),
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

#[derive(Default)]
struct WindowFake {
    calls: Vec<String>,
    pending: bool,
    revision: u64,
}
impl Tools for WindowFake {
    fn view_revision(&self) -> u64 {
        self.revision
    }
    fn needs_verification(&self) -> bool {
        self.pending
    }
    fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
        self.calls.push(name.into());
        match name {
            "ui_click" => self.pending = true,
            "ui_find" => {
                self.pending = false;
                self.revision += 1;
            }
            "key_press" => return Err("观察失败，已离开前台".into()),
            _ => {}
        }
        Ok("观察成功\n窗口观察：内部控件名".into())
    }
}
fn scripted_window(turns: Vec<Vec<&str>>) -> (Result<String, String>, Vec<String>) {
    let mut script = Script(
        turns
            .into_iter()
            .map(|names| Turn {
                continuation: None,
                content: String::new(),
                calls: names
                    .into_iter()
                    .enumerate()
                    .map(|(id, name)| call(&id.to_string(), name, json!({"summary":"已完成"})))
                    .collect(),
            })
            .collect(),
    );
    let mut tools = WindowFake::default();
    let result = run(
        &mut script,
        &mut tools,
        "测试窗口操作",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, detail| assert!(!detail.contains("内部控件名")),
    );
    (result, tools.calls)
}
struct ResearchDeliveryTools {
    calls: Vec<(String, Value)>,
    strict_readback: bool,
    pending_after_write: bool,
    scroll_steps: std::cell::Cell<usize>,
}

impl ResearchDeliveryTools {
    fn new() -> Self {
        Self {
            calls: Vec::new(),
            strict_readback: false,
            pending_after_write: false,
            scroll_steps: std::cell::Cell::new(0),
        }
    }
}

impl Tools for ResearchDeliveryTools {
    fn needs_verification(&self) -> bool {
        self.pending_after_write
    }
    fn call(&mut self, name: &str, args: &Value, _: &Cancel) -> Result<String, String> {
        self.calls.push((name.to_owned(), args.clone()));
        match name {
            "browser_search" => Ok(format!(
                "{}\n窗口观察：以下是当前网页的可访问文字。\n量子退火利用量子隧穿效应探索组合优化问题，Rust 的 tokio 运行时提供异步任务调度和定时器，WebAssembly 常用于浏览器高性能计算。",
                crate::native::BROWSER_SEARCH_READ_MARKER
            )),
            "web_search" => {
                Ok("搜索结果页面文字：\n量子退火利用量子隧穿效应探索组合优化问题，适合求解复杂优化任务。".into())
            }
            "ui_scroll" => {
                let next = self.scroll_steps.get() + 1;
                if next == 1 {
                    Ok("滚动后已读取新画面\n窗口观察：以下是当前网页的可访问文字。\n继续查看下一页的课程说明和项目示例".into())
                } else {
                    Ok("滚动后文字没有变化，请勿重复滚动\n窗口观察：网页正文".into())
                }
            }
            "type_text" | "ui_type" | "ui_sequence" => {
                if self.strict_readback {
                    Ok(match name {
                        "type_text" => "type_text：已通过 AXValue 精确读回当前输入框 23 字，内容与预期完整一致。",
                        "ui_type" => "已向「和 Codex 一起工作」写入并精确读回 23 字，AXValue 与预期完整一致；无需再次 ui_inspect 或 screen_read。",
                        _ => "已写入输入框，并通过 AXValue 精确读回完整内容",
                    }
                    .into())
                } else {
                    Ok("已写入输入框，并通过 AXValue 精确读回完整内容".into())
                }
            }
            other => panic!("unexpected tool: {other}"),
        }
    }
}

fn researched_turn(id: &str, query: &str) -> Turn {
    Turn {
        continuation: None,
        content: String::new(),
        calls: vec![call(id, "browser_search", json!({"query": query}))],
    }
}

fn finish_turn(id: &str, summary: &str) -> Turn {
    Turn {
        continuation: None,
        content: String::new(),
        calls: vec![call(id, "finish", json!({"summary": summary}))],
    }
}

fn write_turn(id: &str, tool: &str, args: Value) -> Turn {
    Turn {
        continuation: None,
        content: String::new(),
        calls: vec![call(id, tool, args)],
    }
}

struct SilentScript(VecDeque<Turn>);
impl Brain for SilentScript {
    fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
        self.0.pop_front().ok_or_else(|| "脚本耗尽".into())
    }
}

fn run_research_delivery(goal: &str, turns: Vec<Turn>) -> (Result<String, String>, ResearchDeliveryTools) {
    let mut brain = SilentScript(turns.into());
    let mut tools = ResearchDeliveryTools::new();
    let result = run(
        &mut brain,
        &mut tools,
        goal,
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    );
    (result, tools)
}

fn run_strict_research_delivery(
    goal: &str,
    turns: Vec<Turn>,
    pending_after_write: bool,
) -> (Result<String, String>, ResearchDeliveryTools) {
    let mut brain = SilentScript(turns.into());
    let mut tools = ResearchDeliveryTools {
        strict_readback: true,
        pending_after_write,
        ..ResearchDeliveryTools::new()
    };
    let result = run(
        &mut brain,
        &mut tools,
        goal,
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    );
    (result, tools)
}

mod compatibility;
mod delivery;
mod failures;
mod interruptions;
mod observation;
mod recovery;
mod research;

#[test]
fn displayed_plans_do_not_dispatch_desktop_calls_or_accept_invalid_steps() {
    let mut brain = SilentScript(VecDeque::from([
        write_turn("a", "update_plan", json!({"steps":["打开页面", "读取标题"]})),
        write_turn("b", "update_plan", json!({"steps":["", "拒绝整组"]})),
        finish_turn("c", "尚未执行。"),
    ]));
    let mut fake = Fake { calls: vec![] };
    let mut shown = vec![];
    run_report(
        &mut brain,
        &mut fake,
        "告诉我操作计划",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |kind, text| {
            if kind.starts_with("计划 · ") {
                shown.push(text.to_owned());
            }
        },
    )
    .unwrap();
    assert!(fake.calls.is_empty());
    assert_eq!(shown, ["打开页面", "读取标题"]);
}
