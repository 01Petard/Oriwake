// [INPUT]: 工具能力阻塞。
// [OUTPUT]: 验证单次恢复及目标限制。
// [POS]: 仅在测试构建中编译，由 harness/tests/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
#[test]
fn incomplete_observation_gets_one_visual_recovery_and_then_continues() {
    struct ObservationTools {
        calls: Vec<String>,
    }
    impl Tools for ObservationTools {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            match name {
                "ui_inspect" => Err("[BLOCKED_OBSERVATION_INCOMPLETE] 窗口观察未完整稳定，无法确认目标".into()),
                "screen_task" => Ok("已点击输入框；动作回执：verification=changed".into()),
                "ui_type" => Ok("已写入目标输入框并读回".into()),
                other => panic!("unexpected tool: {other}"),
            }
        }
    }
    struct Recovery(usize);
    impl Brain for Recovery {
        fn turn(&mut self, messages: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            match self.0 {
                1 => Ok(Turn {
                    continuation: None,
                    content: String::new(),
                    calls: vec![call("1", "ui_inspect", json!({"read_content": true}))],
                }),
                2 => Ok(Turn {
                    continuation: None,
                    content: String::new(),
                    calls: vec![call("2", "screen_task", json!({"goal":"点击输入框"}))],
                }),
                3 => {
                    assert!(messages.iter().any(|message| {
                        message["role"] == "tool"
                            && message["content"]
                                .as_str()
                                .is_some_and(|text| text.contains("verification=changed"))
                    }));
                    Ok(Turn {
                        continuation: None,
                        content: String::new(),
                        calls: vec![call("3", "finish", json!({"summary":"已点击输入框"}))],
                    })
                }
                _ => panic!("recovery must allow the task to finish"),
            }
        }
    }
    let mut brain = Recovery(0);
    let mut tools = ObservationTools { calls: vec![] };
    let reply = run(
        &mut brain,
        &mut tools,
        "打开浏览器搜索小傅哥并整理资料",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(reply, "已点击输入框");
    assert_eq!(tools.calls, ["ui_inspect", "screen_task"]);
    assert_eq!(brain.0, 3);
    assert!(!tool_blocked_capabilities("web_search").contains(&CapabilityBlock::ObservationIncomplete));
    assert!(!tool_blocked_capabilities("read_page").contains(&CapabilityBlock::ObservationIncomplete));
    for name in [
        "screen_read",
        "screen_task",
        "calculator_compute",
        "type_text",
        "key_press",
        "ui_inspect",
        "ui_find",
        "ui_wait",
        "ui_click",
        "ui_type",
        "ui_sequence",
        "ui_check",
        "ui_scroll",
        "list_windows",
        "switch_window",
        "open_app",
        "browser_search",
        "open_url",
        "open_file",
        "open_folder",
    ] {
        assert!(
            tool_blocked_capabilities(name).contains(&CapabilityBlock::ObservationIncomplete),
            "{name} must be blocked when observation is incomplete"
        );
    }
}

#[test]
fn observation_recovery_rejects_ocr_only_or_non_boolean_image() {
    for invalid_image in [Some(json!(false)), Some(json!("true"))] {
        struct ProbeTools {
            calls: Vec<String>,
            args: Vec<Value>,
        }
        impl Tools for ProbeTools {
            fn call(&mut self, name: &str, args: &Value, _: &Cancel) -> Result<String, String> {
                self.calls.push(name.into());
                self.args.push(args.clone());
                if name == "ui_inspect" {
                    return Err("[BLOCKED_OBSERVATION_INCOMPLETE] 窗口观察未完整稳定".into());
                }
                panic!("invalid recovery must not execute: {name} {args}");
            }
        }
        struct ProbeBrain {
            turns: usize,
            image: Option<Value>,
        }
        impl Brain for ProbeBrain {
            fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
                self.turns += 1;
                let mut args = json!({"goal":"点击输入框"});
                if let Some(image) = self.image.clone() {
                    args["image"] = image;
                }
                Ok(if self.turns == 1 {
                    Turn {
                        continuation: None,
                        content: String::new(),
                        calls: vec![call("1", "ui_inspect", json!({"read_content": true}))],
                    }
                } else {
                    Turn {
                        continuation: None,
                        content: String::new(),
                        calls: vec![call("2", "screen_task", args)],
                    }
                })
            }
        }
        let mut brain = ProbeBrain {
            turns: 0,
            image: invalid_image,
        };
        let mut tools = ProbeTools {
            calls: vec![],
            args: vec![],
        };
        let error = run(
            &mut brain,
            &mut tools,
            "把资料写入 Codex 输入框",
            None,
            &Cancel::default(),
            &mut || None,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(error.contains("窗口观察未完整稳定"), "{error}");
        assert_eq!(tools.calls, ["ui_inspect"]);
        assert_eq!(brain.turns, 2, "invalid recovery must close without another model turn");
    }
}

#[test]
fn observation_recovery_executes_only_the_first_visual_call_and_acks_the_batch() {
    struct BatchTools {
        calls: Vec<String>,
    }
    impl Tools for BatchTools {
        fn call(&mut self, name: &str, args: &Value, _: &Cancel) -> Result<String, String> {
            self.calls
                .push(format!("{name}:{}", args["goal"].as_str().unwrap_or("")));
            match name {
                "ui_inspect" => Err("[BLOCKED_OBSERVATION_INCOMPLETE] 稀疏 AX".into()),
                "screen_task" => Ok("已通过视觉恢复定位输入框，verification=changed".into()),
                other => panic!("only the guarded visual recovery may run: {other}"),
            }
        }
    }
    struct BatchBrain {
        turns: usize,
        batch_receipts: Vec<String>,
    }
    impl Brain for BatchBrain {
        fn turn(&mut self, messages: &[Value], _: &Value) -> Result<Turn, String> {
            self.turns += 1;
            match self.turns {
                1 => Ok(Turn {
                    continuation: None,
                    content: String::new(),
                    calls: vec![call("1", "ui_inspect", json!({"read_content": true}))],
                }),
                2 => Ok(Turn {
                    continuation: None,
                    content: String::new(),
                    calls: vec![
                        call("2", "screen_task", json!({"goal":"恢复目标并定位输入框","image":true})),
                        call("3", "ui_type", json!({"label":"Ask anything","text":"资料"})),
                        call("4", "finish", json!({"summary":"不应执行"})),
                    ],
                }),
                3 => {
                    self.batch_receipts = messages
                        .iter()
                        .filter_map(|message| {
                            let id = message["tool_call_id"].as_str()?;
                            (id == "2" || id == "3" || id == "4")
                                .then(|| format!("{id}:{}", message["content"].as_str().unwrap_or("")))
                        })
                        .collect();
                    Ok(finish_turn("5", "已完成视觉恢复"))
                }
                _ => panic!("unexpected extra turn"),
            }
        }
    }
    let mut brain = BatchBrain {
        turns: 0,
        batch_receipts: vec![],
    };
    let mut tools = BatchTools { calls: vec![] };
    let reply = run(
        &mut brain,
        &mut tools,
        "把资料放进 Codex 输入框",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(reply, "已完成视觉恢复");
    assert_eq!(tools.calls, ["ui_inspect:", "screen_task:恢复目标并定位输入框"]);
    assert_eq!(brain.turns, 3);
    assert!(
        brain
            .batch_receipts
            .iter()
            .any(|receipt| { receipt.starts_with("2:") && receipt.contains("verification=changed") })
    );
    assert!(brain.batch_receipts.iter().any(|receipt| {
        receipt.starts_with("3:") && receipt.contains("未执行：观察不完整时只允许一次")
    }));
    assert!(brain.batch_receipts.iter().any(|receipt| {
        receipt.starts_with("4:") && receipt.contains("未执行：观察不完整时只允许一次")
    }));
}

#[test]
fn window_block_is_not_bypassed_by_another_window_tool() {
    struct Blocked {
        calls: Vec<String>,
    }
    impl Tools for Blocked {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            if name == "open_app" {
                return Err("[BLOCKED_WINDOW_NOT_READY] 目标窗口尚未就绪".into());
            }
            panic!("blocked action must not execute: {name}");
        }
    }
    struct Plan(usize);
    impl Brain for Plan {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            let name = if self.0 == 1 { "open_app" } else { "ui_click" };
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call(self.0.to_string().as_str(), name, json!({"name":"Codex"}))],
            })
        }
    }
    let mut tools = Blocked { calls: vec![] };
    let error = run(
        &mut Plan(0),
        &mut tools,
        "打开应用并点击继续",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(error.contains("目标窗口尚未就绪"));
    assert_eq!(tools.calls, ["open_app"]);
}

#[test]
fn app_resolution_block_prevents_guessing_similar_names() {
    struct Apps {
        calls: Vec<(String, Value)>,
    }
    impl Tools for Apps {
        fn call(&mut self, name: &str, args: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push((name.into(), args.clone()));
            if name == "find_apps" {
                return Err("[BLOCKED_APP_NOT_FOUND] 本机未找到名称包含「codex」的应用".into());
            }
            panic!("guessed application lookup must not execute: {name}");
        }
    }
    struct Plan(usize);
    impl Brain for Plan {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            let args = if self.0 == 1 {
                json!({"keyword":"codex"})
            } else {
                json!({"keyword":"chatgpt"})
            };
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call("1", "find_apps", args)],
            })
        }
    }
    let mut tools = Apps { calls: vec![] };
    let error = run(
        &mut Plan(0),
        &mut tools,
        "把资料放进 Codex 输入框",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(error.contains("未找到"));
    assert_eq!(tools.calls.len(), 1);
    assert_eq!(tools.calls[0].1["keyword"], "codex");
}

#[test]
fn explicit_codex_goal_blocks_guessed_aliases_without_dispatch_or_second_model_turn() {
    struct NeverCalled;
    impl Tools for NeverCalled {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            panic!("guessed app must not execute: {name}");
        }
    }
    struct Plan(usize);
    impl Brain for Plan {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            assert_eq!(self.0, 1, "a guessed Codex substitute must close immediately");
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call("1", "open_app", json!({"name":"Chat"}))],
            })
        }
    }
    let mut plan = Plan(0);
    let error = run(
        &mut plan,
        &mut NeverCalled,
        "把资料放进 codex 输入框",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(error.contains("[BLOCKED_APP_NOT_FOUND]"));
    assert!(error.contains("不能") && error.contains("Chat"));
    assert_eq!(plan.0, 1);
}

#[test]
fn codex_guard_allows_exact_codex_lookup_and_blocks_chat_code_aliases() {
    assert!(explicit_app_target("把资料放进 Codex 输入框", "Chat").is_some());
    assert!(explicit_app_target("把资料放进 Codex 输入框", "Code").is_some());
    assert!(explicit_app_target("把资料放进 Codex 输入框", "Chat").is_some());
    assert!(explicit_app_target("把资料放进 Codex 输入框", "Code").is_some());
    for alias in ["Chat", "Code", "Codex Helper"] {
        assert!(guarded_app_error("把资料放进 Codex 输入框", "open_app", &json!({"name": alias})).is_some());
    }
    assert!(guarded_app_error("把资料放进 Codex 输入框", "find_apps", &json!({"keyword":"codex"})).is_none());
    assert!(guarded_app_error("把资料放进 Codex 输入框", "open_app", &json!({"name":"Codex.app"})).is_none());
    for alias in ["ChatGPT", "ChatGPT.app", "com.openai.codex"] {
        assert!(
            guarded_app_error("把资料放进 Codex 输入框", "open_app", &json!({"name": alias})).is_none(),
            "{alias}"
        );
    }
}

#[test]
fn local_app_search_does_not_fall_back_to_web_when_blocked() {
    struct LocalOnly;
    impl Tools for LocalOnly {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            assert_eq!(name, "open_app");
            Err("[BLOCKED_PERMISSION_SCREEN] 无录屏权限".into())
        }
    }
    struct Planner(usize);
    impl Brain for Planner {
        fn turn(&mut self, _: &[Value], tools: &Value) -> Result<Turn, String> {
            assert!(
                tools
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|item| item["function"]["name"] != "web_search")
            );
            self.0 += 1;
            Ok(match self.0 {
                1 => write_turn("external", "browser_search", json!({"query":"项目周报"})),
                2 => write_turn("app", "open_app", json!({"name":"邮件"})),
                3 => write_turn("fallback", "web_search", json!({"query":"项目周报"})),
                _ => panic!("repeated after blocked"),
            })
        }
    }
    let error = run_report(
        &mut Planner(0),
        &mut LocalOnly,
        "在邮件里搜索项目周报",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(error.contains("无录屏权限"));
}

#[test]
fn desktop_block_gets_one_background_research_fallback_and_reports_partial_result() {
    struct ToolsImpl {
        calls: Vec<String>,
    }
    impl Tools for ToolsImpl {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            match name {
                "browser_search" => Err("[BLOCKED_PERMISSION_SCREEN] 当前应用未获录屏权限".into()),
                "web_search" => Ok(format!("关键词「小傅哥 编程资料」的搜索结果：{}", "资料".repeat(800))),
                _ => panic!("unexpected tool: {name}"),
            }
        }
    }
    struct Plan(usize);
    impl Brain for Plan {
        fn turn(&mut self, _: &[Value], tools: &Value) -> Result<Turn, String> {
            self.0 += 1;
            if self.0 == 2 {
                let names = tools
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|tool| tool["function"]["name"].as_str())
                    .collect::<Vec<_>>();
                assert!(names.contains(&"web_search"));
                assert!(names.contains(&"read_page"));
            }
            let name = match self.0 {
                1 => "browser_search",
                2 => "web_search",
                3 => "screen_read",
                _ => panic!("model requested after fallback was closed"),
            };
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call("1", name, json!({"query":"小傅哥 编程资料"}))],
            })
        }
    }
    let mut tools = ToolsImpl { calls: vec![] };
    let answer = run(
        &mut Plan(0),
        &mut tools,
        "打开浏览器搜索小傅哥编程资料",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert!(answer.contains("未完成桌面操作"));
    assert!(answer.contains("未完成的桌面部分"));
    assert!(answer.contains("已核实的部分结果"));
    assert!(answer.contains("资料".repeat(800).as_str()));
    assert_eq!(tools.calls, ["browser_search", "web_search"]);
}
