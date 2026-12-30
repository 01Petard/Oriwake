// [INPUT]: 补充消息和阻塞结果。
// [OUTPUT]: 验证任务改口、取消及中断。
// [POS]: 仅在测试构建中编译，由 harness/tests/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
#[test]
fn window_block_gets_one_read_only_recovery_and_then_continues() {
    struct Board {
        calls: Vec<String>,
    }
    impl Tools for Board {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            match name {
                "open_app" => Err("[BLOCKED_WINDOW_NOT_READY] 目标窗口未就绪".into()),
                "ui_wait" => Ok("目标控件已出现".into()),
                "ui_type" => Ok("已写入并精确读回".into()),
                "finish" => Ok("完成".into()),
                _ => panic!("unexpected tool: {name}"),
            }
        }
    }
    struct Plan(usize);
    impl Brain for Plan {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            let (name, args) = match self.0 {
                1 => ("open_app", json!({"name":"Codex"})),
                2 => ("ui_wait", json!({"label":"和 Codex 一起工作"})),
                3 => ("ui_type", json!({"label":"和 Codex 一起工作","text":"资料"})),
                4 => ("finish", json!({"summary":"已写入"})),
                _ => panic!("too many turns"),
            };
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call(&self.0.to_string(), name, args)],
            })
        }
    }
    let mut tools = Board { calls: vec![] };
    let answer = run(
        &mut Plan(0),
        &mut tools,
        "把资料放进 codex 输入框",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(answer, "已写入");
    assert_eq!(tools.calls, ["open_app", "ui_wait", "ui_type"]);
}

#[test]
fn window_block_recovery_stops_after_one_failed_read_only_probe() {
    struct Board {
        calls: Vec<String>,
    }
    impl Tools for Board {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            match name {
                "open_app" | "ui_wait" => Err("[BLOCKED_WINDOW_NOT_READY] 目标窗口未就绪".into()),
                _ => panic!("blocked action must not execute: {name}"),
            }
        }
    }
    struct Plan(usize);
    impl Brain for Plan {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            let name = if self.0 == 1 { "open_app" } else { "ui_wait" };
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call(&self.0.to_string(), name, json!({"name":"Codex","label":"窗口"}))],
            })
        }
    }
    let mut tools = Board { calls: vec![] };
    let error = run(
        &mut Plan(0),
        &mut tools,
        "把资料放进 codex 输入框",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(error.contains("只读等待或核验"));
    assert_eq!(tools.calls, ["open_app", "ui_wait"]);
}

#[test]
fn window_block_does_not_allow_mutation_or_background_substitution() {
    for (second, expect_mutation) in [("open_app", true), ("web_search", false)] {
        struct Board {
            calls: Vec<String>,
        }
        impl Tools for Board {
            fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
                self.calls.push(name.into());
                if name == "open_app" {
                    return Err("[BLOCKED_WINDOW_NOT_READY] 目标窗口未就绪".into());
                }
                panic!("blocked call must not execute: {name}");
            }
        }
        struct Plan(usize, &'static str);
        impl Brain for Plan {
            fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
                self.0 += 1;
                let name = if self.0 == 1 { "open_app" } else { self.1 };
                Ok(Turn {
                    continuation: None,
                    content: String::new(),
                    calls: vec![call(&self.0.to_string(), name, json!({"name":"Codex","query":"资料"}))],
                })
            }
        }
        let mut tools = Board { calls: vec![] };
        let error = run(
            &mut Plan(0, second),
            &mut tools,
            "把资料放进 codex 输入框",
            None,
            &Cancel::default(),
            &mut || None,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(error.contains("目标窗口未就绪"));
        assert_eq!(tools.calls, ["open_app"]);
        assert_eq!(expect_mutation, second == "open_app");
    }
}

#[test]
fn failed_background_fallback_stops_without_spending_the_step_budget() {
    struct Blocked;
    impl Tools for Blocked {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            match name {
                "open_app" => Err("[BLOCKED_PERMISSION_AX] 需要辅助功能权限".into()),
                "web_search" => Err("网络不可用".into()),
                _ => panic!("unexpected tool: {name}"),
            }
        }
    }
    struct Plan(usize);
    impl Brain for Plan {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            assert!(self.0 <= 2, "fallback should close immediately");
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call(
                    "1",
                    if self.0 == 1 { "open_app" } else { "web_search" },
                    json!({"query":"x"}),
                )],
            })
        }
    }
    let error = run(
        &mut Plan(0),
        &mut Blocked,
        "打开应用搜索资料",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(error.contains("需要辅助功能权限"));
    assert_eq!(Plan(0).0, 0);
}

#[test]
fn locked_screen_stops_immediately_without_background_substitution() {
    struct Locked {
        calls: Vec<String>,
    }
    impl Tools for Locked {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            match name {
                "browser_search" => Err("[BLOCKED_SCREEN_LOCKED] 屏幕已锁定，解锁后重试".into()),
                _ => panic!("locked screen must not execute a fallback: {name}"),
            }
        }
    }
    struct Plan(usize);
    impl Brain for Plan {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            let name = match self.0 {
                1 => "browser_search",
                2 => "web_search",
                _ => panic!("locked screen must stop without another model step"),
            };
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call("1", name, json!({"query":"小傅哥 编程资料"}))],
            })
        }
    }
    let mut tools = Locked { calls: vec![] };
    let mut plan = Plan(0);
    let error = run(
        &mut plan,
        &mut tools,
        "打开浏览器，搜索小傅哥，编程资料，之后放到 codex 输入框里。",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(error.contains("[BLOCKED_SCREEN_LOCKED]"));
    assert!(error.contains("解锁 Mac 后重新提交原任务"));
    assert_eq!(tools.calls, ["browser_search"]);
    assert_eq!(plan.0, 1, "locked screen must not request another model turn");
}

#[test]
fn locked_screen_records_supplement_without_another_model_turn() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    struct Locked {
        calls: Vec<String>,
        interjected: Rc<Cell<bool>>,
    }
    impl Tools for Locked {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            assert_eq!(name, "browser_search");
            self.interjected.set(true);
            Err("[BLOCKED_SCREEN_LOCKED] 屏幕已锁定，解锁后重试".into())
        }
    }
    struct Plan(usize);
    impl Brain for Plan {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            assert_eq!(self.0, 1, "supplement must not trigger another model turn");
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call("1", "browser_search", json!({"query":"小傅哥 编程资料"}))],
            })
        }
    }
    let interjected = Rc::new(Cell::new(false));
    let mut tools = Locked {
        calls: vec![],
        interjected: interjected.clone(),
    };
    let logs = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
    let log_sink = logs.clone();
    let mut plan = Plan(0);
    let error = run(
        &mut plan,
        &mut tools,
        "打开浏览器，搜索小傅哥，编程资料，之后放到 codex 输入框里。",
        None,
        &Cancel::default(),
        &mut || interjected.replace(false).then(|| "改成只看官网".to_owned()),
        &mut |kind, detail| {
            log_sink.borrow_mut().push((kind.to_owned(), detail.to_owned()));
        },
    )
    .unwrap_err();
    assert!(error.contains("[BLOCKED_SCREEN_LOCKED]"));
    assert_eq!(plan.0, 1);
    assert_eq!(tools.calls, ["browser_search"]);
    assert!(
        logs.borrow()
            .iter()
            .any(|(kind, detail)| { kind == "智能体 · 补充" && detail.contains("改成只看官网") })
    );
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
    assert!(parse_turn(&json!({"message":{"tool_calls":[{"function":{"name":"x","arguments":"no"}}]}})).is_err());
}

#[test]
fn loops_with_observations_until_finish() {
    let mut brain = Script(VecDeque::from(vec![
        Turn {
            continuation: None,
            content: String::new(),
            calls: vec![call("1", "web_search", json!({"query": "小福哥 资料"}))],
        },
        Turn {
            continuation: None,
            content: String::new(),
            calls: vec![
                call("2", "open_app", json!({"name": "不存在的应用"})),
                call("3", "write_desktop_file", json!({"title": "资料", "content": "正文"})),
            ],
        },
        Turn {
            continuation: None,
            content: String::new(),
            calls: vec![call("4", "finish", json!({"summary": "已整理并保存到桌面"}))],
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
    assert_eq!(tools.calls, ["web_search", "open_app", "write_desktop_file"]);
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
                    continuation: None,
                    content: String::new(),
                    calls: vec![call("1", "web_search", json!({"query": "天气"}))],
                });
            }
            // The queued utterance arrives as a user message, original goal stays.
            assert!(messages.iter().any(|m| {
                m["role"] == "user" && m["content"].as_str().unwrap_or("").contains("补充说：等一下")
            }));
            assert!(messages.iter().any(|m| m["content"] == "搜索天气整理到桌面"));
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![
                    call("2", "write_desktop_file", json!({"title":"天气","content":"天气资料"})),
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
fn supplement_during_model_turn_retires_old_action() {
    let (tx, rx) = std::sync::mpsc::channel();
    struct Late(usize, std::sync::mpsc::Sender<String>);
    impl Brain for Late {
        fn turn(&mut self, messages: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            let next =
                if self.0 == 1 {
                    self.1.send("不是天津，是北京".into()).unwrap();
                    call("old", "key_press", json!({"key":"return"}))
                } else {
                    assert!(messages.iter().any(|m| m["content"] == "搜索天气写进这个 Excel 表"));
                    assert!(messages.iter().any(|m| m["content"] == "不是天津，是北京"));
                    assert!(
                        messages.iter().any(|m| m["tool_call_id"] == "old"
                            && m["content"].as_str().is_some_and(|s| s.contains("未执行")))
                    );
                    call("done", "finish", json!({"summary":"已收到北京这一更正"}))
                };
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![next],
            })
        }
    }
    let mut tools = Fake { calls: vec![] };
    let answer = run(
        &mut Late(0, tx),
        &mut tools,
        "搜索天气写进这个 Excel 表",
        None,
        &Cancel::default(),
        &mut || rx.try_recv().ok(),
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(answer, "已收到北京这一更正");
    assert!(tools.calls.is_empty(), "old Return must never be posted");
}
#[test]
fn correction_during_tool_retires_remaining_calls_and_keeps_outcome() {
    let task = Cancel::default();
    let (tx, rx) = std::sync::mpsc::channel();
    struct Planner(usize);
    impl Brain for Planner {
        fn turn(&mut self, messages: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            let calls = if self.0 == 1 {
                vec![
                    call("first", "key_press", json!({"key":"return"})),
                    call("stale", "write_desktop_file", json!({"title":"old"})),
                ]
            } else {
                assert!(messages.iter().any(|m| {
                    m["tool_call_id"] == "first" && m["content"].as_str().is_some_and(|s| s.contains("已有执行回执"))
                }));
                assert!(messages.iter().any(
                    |m| m["tool_call_id"] == "stale" && m["content"].as_str().is_some_and(|s| s.contains("未执行"))
                ));
                assert!(messages.iter().any(|m| {
                    m["role"] == "user" && m["content"].as_str().is_some_and(|s| s.contains("改成北京"))
                }));
                vec![call("done", "finish", json!({"summary":"已接收更正"}))]
            };
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls,
            })
        }
    }
    struct Executor {
        task: Cancel,
        tx: std::sync::mpsc::Sender<String>,
        calls: Vec<String>,
        retired: bool,
    }
    impl Tools for Executor {
        fn call(&mut self, name: &str, _: &Value, scope: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            self.tx.send("改成北京".into()).unwrap();
            self.task.revise();
            assert!(scope.check().is_err());
            Ok("动作已提交".into())
        }
        fn intent_changed(&mut self, may_have_mutated: bool) {
            self.retired |= may_have_mutated;
        }
    }
    let mut executor = Executor {
        task: task.clone(),
        tx,
        calls: vec![],
        retired: false,
    };
    let answer = run(
        &mut Planner(0),
        &mut executor,
        "打开当前引导",
        None,
        &task,
        &mut || rx.try_recv().ok(),
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(answer, "已接收更正");
    assert_eq!(executor.calls, ["key_press"]);
    assert!(executor.retired);
}

#[test]
fn plain_answer_and_cancellation() {
    let mut brain = Script(VecDeque::from(vec![Turn {
        continuation: None,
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
