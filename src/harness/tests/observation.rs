// [INPUT]: 窗口观察与写入回执。
// [OUTPUT]: 验证观察更新和写保护。
// [POS]: 仅在测试构建中编译，由 harness/tests/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
#[test]
fn next_action_needs_new_observation() {
    let (result, calls) = scripted_window(vec![
        vec!["open_app", "key_press", "finish"],
        vec!["ui_click", "finish"],
        vec!["finish"],
        vec!["ui_find"],
        vec!["finish"],
    ]);
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(calls, ["open_app", "ui_click", "ui_find"]);
}
#[test]
fn failed_click_can_finish_after_exact_read_only_verification() {
    #[derive(Default)]
    struct Verification {
        pending: bool,
        calls: Vec<String>,
    }
    impl Tools for Verification {
        fn needs_verification(&self) -> bool {
            self.pending
        }

        fn call(&mut self, name: &str, args: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            match name {
                "ui_click" => {
                    self.pending = true;
                    Err("尚未收到点击回执。\n窗口观察：创建窗口".into())
                }
                "ui_inspect" => {
                    assert_eq!(args["expected_text"], "新文档");
                    self.pending = false;
                    Ok("已核验结果文字：新文档".into())
                }
                _ => panic!("unexpected tool {name}"),
            }
        }
    }

    let mut planner = Script(VecDeque::from([
        write_turn("click", "ui_click", json!({"label": "创建"})),
        finish_turn("early", "已完成"),
        write_turn("verify", "ui_inspect", json!({"expected_text": "新文档"})),
        finish_turn("verified", "已核实新文档"),
    ]));
    let mut tools = Verification::default();
    let answer = run_report(
        &mut planner,
        &mut tools,
        "点击创建并核对新文档",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(answer.outcome, TaskOutcome::Completed);
    assert_eq!(tools.calls, ["ui_click", "ui_inspect"]);
}

#[test]
fn unverified_action_cannot_finish_or_replay() {
    for sequence in [
        vec![vec!["ui_click"], vec!["finish"], vec!["finish"]],
        vec![vec!["ui_click"], vec!["ui_inspect"], vec!["ui_click"], vec!["ui_click"]],
        vec![vec!["key_press"], vec!["finish"]],
    ] {
        let (result, calls) = scripted_window(sequence);
        assert!(result.is_err());
        assert_eq!(calls.iter().filter(|c| ui_action(c)).count(), 1);
    }
}
#[test]
fn failed_prevalidation_does_not_block_the_next_legitimate_edit() {
    struct Probe {
        pending: bool,
    }
    impl Tools for Probe {
        fn needs_verification(&self) -> bool {
            self.pending
        }
        fn call(&mut self, name: &str, args: &Value, _: &Cancel) -> Result<String, String> {
            if name == "ui_type" && args["text"].as_str() == Some("") {
                return Err(format!(
                    "请输入 1 至 {AGENT_EDIT_TEXT_MAX} 个字符的编辑区文本（允许换行和制表符）"
                ));
            }
            if name == "ui_type" {
                self.pending = false;
                return Ok("已向「和 Codex 一起工作」写入并精确读回 12 字，AXValue 与预期完整一致；无需再次 ui_inspect 或 screen_read。".into());
            }
            if name == "finish" {
                return Ok(args["summary"].as_str().unwrap_or("").into());
            }
            Err("unexpected tool".into())
        }
    }
    struct Model {
        turn: usize,
    }
    impl Brain for Model {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.turn += 1;
            let (id, name, args) = match self.turn {
                1 => ("1", "ui_type", json!({"label":"和 Codex 一起工作","text":""})),
                2 => (
                    "2",
                    "ui_type",
                    json!({"label":"和 Codex 一起工作","text":"第一行\n第二行"}),
                ),
                3 => ("3", "finish", json!({"summary":"已写入 Codex 输入框"})),
                _ => return Err("unexpected model turn".into()),
            };
            Ok(Turn {
                content: String::new(),
                continuation: None,
                calls: vec![Call {
                    id: id.into(),
                    name: name.into(),
                    args,
                }],
            })
        }
    }
    let mut brain = Model { turn: 0 };
    let mut tools = Probe { pending: false };
    let result = run(
        &mut brain,
        &mut tools,
        "把结果写到 Codex 输入框",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(result, "已写入 Codex 输入框");
    assert_eq!(brain.turn, 3);
}
#[test]
fn new_view_permits_same_action() {
    let (result, calls) = scripted_window(vec![
        vec!["ui_click"],
        vec!["ui_find"],
        vec!["ui_click"],
        vec!["ui_find"],
        vec!["finish"],
    ]);
    assert!(result.is_ok());
    assert_eq!(calls.len(), 4);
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
    assert!(names.contains(&"open_file"));
    assert!(names.contains(&"open_folder"));
    assert!(names.contains(&"ui_scroll"));
    assert!(names.contains(&"list_windows"));
    assert!(names.contains(&"switch_window"));
    assert!(SYSTEM.contains("screen_task"));
    assert!(SYSTEM.contains("open_file"));
}

#[test]
fn compact_browser_catalog_covers_browser_interaction_and_finds_apps() {
    assert!(browser_goal("请打开 https://example.com/，读取网页正文并回答"));
    assert!(browser_goal("搜索编程语言技术指标"));
    assert!(browser_goal(
        "打开浏览器，搜索小傅哥，编程资料，之后放到 codex 输入框里。"
    ));
    assert!(browser_goal("打开 https://example.com/，点击登录并填写密码"));
    assert!(browser_goal("打开 https://example.com/ 并下载文件"));
    for goal in [
        "搜索资料并写入桌面文档",
        "继续处理刚才的表格",
        "打开浏览器查汇率，然后用计算器换算",
        "浏览器下载后在访达重命名",
    ] {
        assert!(!browser_goal(goal), "{goal}");
    }
    let compact = browser_schemas();
    let names: Vec<&str> = compact
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    for required in [
        "browser_search",
        "open_url",
        "screen_read",
        "ui_scroll",
        "ui_type",
        "type_text",
        "ui_check",
        "ui_sequence",
        "find_apps",
        "list_running_apps",
        "finish",
    ] {
        assert!(names.contains(&required));
    }
    assert!(!names.contains(&"write_desktop_file"));
    assert!(!names.contains(&crate::documents::workbook::TOOL));
    assert!(!names.contains(&"web_search"));
    assert!(!names.contains(&"read_page"));
    let research = browser_research_schemas();
    let research_names: Vec<&str> = research
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert!(research_names.contains(&"web_search"));
    assert!(research_names.contains(&"read_page"));
    assert!(compact.to_string().len() < schemas().to_string().len() * 3 / 4);
}

#[test]
fn capability_codes_are_recognized_only_from_the_first_line() {
    assert_eq!(
        capability_block("[BLOCKED_PERMISSION_AX] 需要辅助功能权限\n窗口观察：权限详情"),
        Some(CapabilityBlock::Accessibility)
    );
    assert_eq!(
        capability_block("[BLOCKED_OBSERVATION_INCOMPLETE] 窗口观察未完整稳定"),
        Some(CapabilityBlock::ObservationIncomplete)
    );
    assert_eq!(
        capability_block(WRITE_PROTECTION_BLOCK),
        Some(CapabilityBlock::WriteProtection)
    );
    assert_eq!(
        capability_block("工具说明包含 [BLOCKED_WINDOW_NOT_READY] 但不是首行错误"),
        None
    );
    assert_eq!(capability_block(&format!("工具说明\n{WRITE_PROTECTION_BLOCK}")), None);
    assert_eq!(capability_block("[BLOCKED_UNKNOWN] 新错误"), None);
}

#[test]
fn write_protection_blocks_every_tool_including_finish() {
    let state = BlockState {
        code: CapabilityBlock::WriteProtection,
        reason: WRITE_PROTECTION_BLOCK.into(),
        background_attempted: false,
        background_result: Some((
            "资料".into(),
            "web_search".into(),
            "量子退火利用量子隧穿效应探索组合优化问题".into(),
        )),
        window_recovery_attempted: false,
        observation_visual_recovery_attempted: false,
    };
    assert!(!block_can_request_recovery(&state));
    for name in [
        "ui_inspect",
        "ui_find",
        "ui_wait",
        "screen_read",
        "web_search",
        "read_page",
        "find_files",
        "list_folder",
        "list_windows",
        "find_apps",
        "screen_task",
        "type_text",
        "key_press",
        "ui_type",
        "ui_sequence",
        "finish",
        "never_known_tool",
    ] {
        assert!(blocked_for(name, &state), "{name} bypassed write protection");
    }
    let result = finish_blocked(&state, "页面资料", &[], &mut |_, _| {});
    assert_eq!(result, Err(WRITE_PROTECTION_BLOCK.into()));
}

#[test]
fn write_protection_barrier_stops_batch_and_never_wraps_research() {
    struct BarrierTools {
        calls: Vec<String>,
    }
    impl Tools for BarrierTools {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            match name {
                "ui_type" => Err(WRITE_PROTECTION_BLOCK.into()),
                "web_search" => panic!("write barrier must not allow research fallback"),
                other => panic!("write barrier executed a second tool: {other}"),
            }
        }
    }
    struct BatchBarrier(usize);
    impl Brain for BatchBarrier {
        fn turn(&mut self, messages: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            assert_eq!(self.0, 1, "write barrier must not request another model turn");
            assert!(!messages.iter().any(|message| {
                message["content"]
                    .as_str()
                    .is_some_and(|text| text.contains("量子隧穿效应"))
            }));
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![
                    call("1", "ui_type", json!({"label":"输入框","text":"草稿"})),
                    call("2", "web_search", json!({"query":"量子退火"})),
                    call("3", "finish", json!({"summary":"绕过完成"})),
                ],
            })
        }
    }
    let mut brain = BatchBarrier(0);
    let mut tools = BarrierTools { calls: vec![] };
    let result = run(
        &mut brain,
        &mut tools,
        "把资料写入输入框",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    );
    assert_eq!(result, Err(WRITE_PROTECTION_BLOCK.into()));
    assert_eq!(tools.calls, ["ui_type"]);
    assert_eq!(brain.0, 1);
}

#[test]
fn write_protection_ok_receipt_also_trips_the_barrier() {
    struct OkBarrier {
        calls: Vec<String>,
    }
    impl Tools for OkBarrier {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            match name {
                "ui_inspect" => Ok(format!("{WRITE_PROTECTION_BLOCK}\n窗口观察：敏感草稿正文")),
                other => panic!("ok write barrier allowed another tool: {other}"),
            }
        }
    }
    struct Plan(usize);
    impl Brain for Plan {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            assert_eq!(self.0, 1, "Ok write barrier must stop without another model turn");
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![
                    call("1", "ui_inspect", json!({"read_content":true})),
                    call("2", "finish", json!({"summary":"绕过完成"})),
                ],
            })
        }
    }
    let mut brain = Plan(0);
    let mut tools = OkBarrier { calls: vec![] };
    let result = run(
        &mut brain,
        &mut tools,
        "观察窗口",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    );
    assert_eq!(result, Err(WRITE_PROTECTION_BLOCK.into()));
    assert_eq!(tools.calls, ["ui_inspect"]);
    assert_eq!(brain.0, 1);
    assert!(!WRITE_PROTECTION_BLOCK.contains("敏感草稿正文"));
}

#[test]
fn write_protection_finish_result_is_not_wrapped_or_researched() {
    let material = "量子退火利用量子隧穿效应探索组合优化问题，适合求解复杂优化任务";
    let result = finish_partial_or_error(
        &format!("{WRITE_PROTECTION_BLOCK}\n草稿正文"),
        material,
        &[],
        None,
        true,
    );
    assert_eq!(result, Err(WRITE_PROTECTION_BLOCK.into()));
    let result = finish_error_or_preserve(WRITE_PROTECTION_BLOCK, material, &[], None, false);
    assert_eq!(result, Err(WRITE_PROTECTION_BLOCK.into()));
}
