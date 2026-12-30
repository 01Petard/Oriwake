// [INPUT]: 交付工具与模拟资料。
// [OUTPUT]: 验证回车、保存和正文写入证据。
// [POS]: 仅在测试构建中编译，由 harness/tests/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
#[test]
fn background_research_does_not_get_a_browser_evidence_hint() {
    struct HintBrain {
        requests: usize,
        hint_leaked: bool,
    }
    impl Brain for HintBrain {
        fn turn(&mut self, messages: &[Value], _: &Value) -> Result<Turn, String> {
            self.requests += 1;
            Ok(if self.requests == 1 {
                Turn {
                    continuation: None,
                    content: String::new(),
                    calls: vec![call("1", "web_search", json!({"query": "量子退火"}))],
                }
            } else {
                self.hint_leaked = messages.iter().any(|message| {
                    message["content"]
                        .as_str()
                        .is_some_and(|text| text.contains("本回执已包含来自当前浏览器的实际页面文字"))
                });
                finish_turn("2", "已据后台资料回答")
            })
        }
    }
    let mut brain = HintBrain {
        requests: 0,
        hint_leaked: false,
    };
    let mut tools = ResearchDeliveryTools::new();
    let answer = run(
        &mut brain,
        &mut tools,
        "后台搜索量子退火资料后直接回答",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(answer, "已据后台资料回答");
    assert!(!brain.hint_leaked);
}

#[test]
fn local_delivery_completion_requires_exact_readback_and_no_pending_verification() {
    let goal = "打开浏览器搜索量子退火，之后把资料放到 Codex 输入框里";
    let text = "量子退火利用量子隧穿效应探索组合优化问题，适合求解复杂优化任务";

    let (weak, tools) = run_research_delivery(
        goal,
        vec![
            researched_turn("1", "量子退火"),
            write_turn("2", "type_text", json!({"text": text})),
            finish_turn("3", "已写入，尚未发送"),
        ],
    );
    assert_eq!(weak.unwrap(), "已写入，尚未发送");
    assert_eq!(tools.calls.len(), 2);
    assert_eq!(tools.calls.iter().filter(|(name, _)| name == "finish").count(), 0);

    let (pending, tools) = run_strict_research_delivery(
        goal,
        vec![
            researched_turn("1", "量子退火"),
            write_turn("2", "type_text", json!({"text": text})),
            finish_turn("3", "已写入，尚未发送"),
            finish_turn("4", "已写入，尚未发送"),
        ],
        true,
    );
    assert!(pending.unwrap_err().contains("未核实结果"));
    assert_eq!(tools.calls.len(), 2);
}

#[test]
fn local_delivery_completion_uses_only_the_current_write_and_respects_submit_requests() {
    let material = "量子退火利用量子隧穿效应探索组合优化问题，适合求解复杂优化任务";
    let goal = "打开浏览器搜索量子退火，之后把资料放到 Codex 输入框里";
    let (query_only, tools) = run_research_delivery(
        goal,
        vec![
            researched_turn("1", "量子退火"),
            write_turn("2", "ui_sequence", json!({"steps":[{"op":"type","text":material}]})),
            write_turn("3", "type_text", json!({"text":"量子退火"})),
            finish_turn("4", "已完成"),
        ],
    );
    // The earlier substantive batch write must not let this query-only
    // type_text trigger the local auto-close. It must ask the model again.
    assert_eq!(query_only.unwrap(), "已完成");
    assert_eq!(tools.calls.len(), 3);

    struct SubmitTools {
        calls: Vec<String>,
    }
    impl Tools for SubmitTools {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            match name {
                "browser_search" => Ok(format!(
                    "{}\n窗口观察：以下是当前网页的可访问文字。\n量子退火利用量子隧穿效应探索组合优化问题，适合求解复杂优化任务",
                    crate::native::BROWSER_SEARCH_READ_MARKER
                )),
                "type_text" => Ok("type_text：已通过 AXValue 精确读回当前输入框 23 字，内容与预期完整一致。".into()),
                "key_press" => Ok("已按下 return 并读取到发送后的页面".into()),
                other => panic!("unexpected tool: {other}"),
            }
        }
    }
    let mut submit_brain = SilentScript(VecDeque::from(vec![
        researched_turn("1", "量子退火"),
        write_turn("2", "type_text", json!({"text": material})),
        write_turn("3", "key_press", json!({"key":"return"})),
        finish_turn("4", "已发送"),
    ]));
    let mut submit_tools = SubmitTools { calls: vec![] };
    let submit = run(
        &mut submit_brain,
        &mut submit_tools,
        "打开浏览器搜索量子退火，把资料放到 Codex 输入框里并发送",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    );
    assert_eq!(submit.unwrap(), "已发送");
    assert_eq!(submit_tools.calls, ["browser_search", "type_text", "key_press"]);
}

#[test]
fn automatic_delivery_summary_rejects_unsafe_inputs() {
    let goal = "搜索资料放到输入框";
    assert!(automatic_delivery_summary(goal, &[], "", true, true, false, None, false, false).is_none());
    assert!(automatic_delivery_summary(goal, &[], "资料", true, false, false, None, false, false).is_none());
    assert!(automatic_delivery_summary(goal, &[], "资料", true, true, true, None, false, false).is_none());
    assert!(automatic_delivery_summary(goal, &[], "资料", true, true, false, Some("错误"), false, false).is_none());
    assert!(automatic_delivery_summary(goal, &[], "资料", true, true, false, None, true, false).is_none());
    assert!(automatic_delivery_summary(goal, &[], "资料", true, true, false, None, false, true).is_none());
    assert!(
        automatic_delivery_summary(
            goal,
            &["量子退火".into()],
            "实际资料正文",
            true,
            true,
            false,
            None,
            false,
            false
        )
        .is_some()
    );
}

#[test]
fn research_delivery_accepts_substantive_material_through_all_input_tools() {
    let cases = [
        (
            "打开浏览器搜索量子退火，之后把资料放到 Notion 输入框里",
            "量子退火",
            "type_text",
            json!({"text":"量子退火利用量子隧穿效应探索组合优化问题，相关资料已整理"}),
        ),
        (
            "搜索 Rust 异步编程，之后把资料放进编辑器窗口",
            "Rust 异步编程",
            "ui_type",
            json!({"label":"编辑器","text":"Rust 的 tokio 运行时提供异步任务调度和定时器"}),
        ),
        (
            "搜索 WebAssembly 性能资料，之后粘贴到文档输入框",
            "WebAssembly 性能",
            "ui_sequence",
            json!({"steps":[{"op":"type","text":"WebAssembly 常用于浏览器高性能计算和模块化执行"}]}),
        ),
    ];
    for (goal, query, tool, args) in cases {
        let (result, tools) = run_research_delivery(
            goal,
            vec![
                researched_turn("1", query),
                write_turn("2", tool, args),
                finish_turn("3", "已把实际资料写入目标输入框，没有发送"),
            ],
        );
        assert_eq!(
            result.expect("substantive material should complete the delivery"),
            "已把实际资料写入目标输入框，没有发送"
        );
        assert_eq!(tools.calls.len(), 2);
        assert_eq!(tools.calls[0].0, "browser_search");
        assert_eq!(tools.calls[1].0, tool);
    }
}

#[test]
fn enter_claims_require_a_real_key_press_and_can_be_removed() {
    let goal = "打开浏览器搜索量子退火，之后把资料放到 Notion 输入框里";
    let material = "量子退火利用量子隧穿效应探索组合优化问题，相关资料已整理";
    let (repeated, tools) = run_research_delivery(
        goal,
        vec![
            researched_turn("1", "量子退火"),
            write_turn("2", "type_text", json!({"text": material})),
            finish_turn("3", "资料已写入，并已按回车读回核对"),
            finish_turn("4", "资料已写入，并已按回车读回核对"),
        ],
    );
    let partial = repeated.expect("verified research must survive an unsupported Enter claim");
    assert!(partial.contains("未完成桌面操作"));
    assert!(partial.contains("没有成功执行 Return/Enter"));
    assert!(partial.contains("量子退火利用量子隧穿效应探索组合优化问题"));
    assert!(!tools.calls.iter().any(|(name, _)| name == "key_press"));

    let (corrected, tools) = run_research_delivery(
        goal,
        vec![
            researched_turn("1", "量子退火"),
            write_turn("2", "type_text", json!({"text": material})),
            finish_turn("3", "资料已写入，并已按回车读回核对"),
            finish_turn("4", "资料已写入，没有按回车，也没有发送"),
        ],
    );
    assert_eq!(
        corrected.expect("truthful correction should pass"),
        "资料已写入，没有按回车，也没有发送"
    );
    assert!(!tools.calls.iter().any(|(name, _)| name == "key_press"));
}

#[test]
fn query_status_text_is_not_verified_research_material() {
    let queries = vec!["量子退火".to_owned()];
    assert!(partial_result_material("量子退火", &queries).is_none());
    assert!(partial_result_material("量子退火\n已完成整理", &queries).is_none());
    let material = partial_result_material(
        "量子退火利用量子隧穿效应探索组合优化问题，适合求解复杂优化任务",
        &queries,
    )
    .expect("substantive page body must count as verified material");
    assert!(material.contains("量子隧穿效应"));
}

#[test]
fn observation_block_after_research_preserves_material_when_visual_recovery_fails() {
    struct ObservationAfterResearchTools {
        calls: Vec<String>,
    }
    impl Tools for ObservationAfterResearchTools {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.to_owned());
            match name {
                "browser_search" => Ok(format!(
                    "{}\n窗口观察：以下是当前网页的可访问文字。\n小傅哥的 bugstack 虫洞栈包含 RoadMap 编程路书、Java 数据结构与算法和项目实战资料。",
                    crate::native::BROWSER_SEARCH_READ_MARKER
                )),
                "ui_wait" => Err("[BLOCKED_OBSERVATION_INCOMPLETE] Codex 窗口观察未完整稳定，无法确认输入框".into()),
                "screen_task" => Err("[BLOCKED_OBSERVATION_INCOMPLETE] 视觉恢复仍未取得可核实结果".into()),
                other => panic!("unexpected tool: {other}"),
            }
        }
    }
    struct ObservationAfterResearchBrain(usize);
    impl Brain for ObservationAfterResearchBrain {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            Ok(match self.0 {
                1 => researched_turn("1", "小傅哥 编程资料"),
                2 => Turn {
                    continuation: None,
                    content: String::new(),
                    calls: vec![
                        call("2", "ui_wait", json!({"label":"Ask anything"})),
                        call("3", "screen_task", json!({"goal":"点击 Codex 输入框"})),
                    ],
                },
                3 => Turn {
                    continuation: None,
                    content: String::new(),
                    calls: vec![call("4", "screen_task", json!({"goal":"再次尝试点击输入框"}))],
                },
                _ => panic!("recovery failure must not request a second attempt"),
            })
        }
    }
    let mut brain = ObservationAfterResearchBrain(0);
    let mut tools = ObservationAfterResearchTools { calls: vec![] };
    let partial = run(
        &mut brain,
        &mut tools,
        "打开浏览器，搜索“小傅哥 编程资料”，之后放到 Codex 输入框里",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .expect("verified page material must survive an incomplete target observation");
    assert!(partial.contains("未完成桌面操作"));
    assert!(partial.contains("视觉恢复仍未取得可核实结果"));
    assert!(partial.contains("观察不完整不表示控件不存在"));
    assert!(partial.contains("RoadMap 编程路书"));
    assert_eq!(tools.calls, ["browser_search", "ui_wait", "screen_task"]);
    assert_eq!(brain.0, 3);
}

#[test]
fn pending_write_without_another_tool_call_keeps_research_and_reports_unverified() {
    let goal = "打开浏览器搜索量子退火，之后把资料放到 Codex 输入框里";
    let material = "量子退火利用量子隧穿效应探索组合优化问题，适合求解复杂优化任务";
    let (result, tools) = run_strict_research_delivery(
        goal,
        vec![
            researched_turn("1", "量子退火"),
            write_turn("2", "type_text", json!({"text": material})),
            Turn {
                continuation: None,
                content: String::new(),
                calls: vec![],
            },
        ],
        true,
    );
    let error = result.expect_err("pending write must never be reported as completed");
    assert!(error.contains("动作已提交，但未核实结果"));
    assert!(error.contains("量子退火利用量子隧穿效应探索组合优化问题"));
    assert_eq!(tools.calls.len(), 2);
    assert_eq!(tools.calls[1].0, "type_text");
}

#[test]
fn budget_exhaustion_keeps_verified_browser_material() {
    struct BudgetBrain {
        steps: usize,
    }
    impl Brain for BudgetBrain {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.steps += 1;
            Ok(if self.steps == 1 {
                researched_turn("1", "量子退火")
            } else {
                write_turn(
                    &self.steps.to_string(),
                    "web_search",
                    json!({"query": format!("量子退火 补充 {}", self.steps)}),
                )
            })
        }
        fn wrap_up(&mut self, _: &str, _: &str) -> Result<String, String> {
            Ok("根据已有资料整理".into())
        }
    }
    let mut brain = BudgetBrain { steps: 0 };
    let mut tools = ResearchDeliveryTools::new();
    let answer = run(
        &mut brain,
        &mut tools,
        "打开浏览器搜索量子退火，之后把资料放到 Notion 输入框里",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .expect("partial answer must retain verified browser material");
    assert_eq!(brain.steps, MAX_STEPS);
    assert!(answer.contains("未完成桌面操作"));
    assert!(answer.contains("量子退火利用量子隧穿效应探索组合优化问题"));
}

#[test]
fn general_mode_allows_table_delivery_without_keyword_hit() {
    // 词表未命中（「记成一张 Excel 表」不在 table_requested/conversion_tool
    // 的动词表里）时走通用模式；模型自己判断要建表并调用工具，必须放行。
    let goal = "帮我把今天的天气记成一张 Excel 表";
    assert!(!crate::documents::workbook::table_requested(goal));
    assert_eq!(crate::services::research::conversion_tool(goal), None);
    struct GeneralTools(Vec<String>);
    impl Tools for GeneralTools {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.0.push(name.to_owned());
            match name {
                crate::documents::workbook::TABLE_TOOL => Ok("Excel 表格已保存并核对：资料.xlsx".into()),
                other => panic!("unexpected tool: {other}"),
            }
        }
    }
    let mut brain = Script(VecDeque::from([
        write_turn(
            "1",
            crate::documents::workbook::TABLE_TOOL,
            json!({
                "title": "天气", "headers": ["城市", "天气"],
                "rows": [["天津", "晴"]]
            }),
        ),
        finish_turn("2", "已生成表格"),
    ]));
    let mut tools = GeneralTools(Vec::new());
    let result = run(
        &mut brain,
        &mut tools,
        goal,
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(tools.0, [crate::documents::workbook::TABLE_TOOL]);
    assert!(result.contains("资料.xlsx"));
}

#[test]
fn visual_stop_closes_tool_before_any_further_action() {
    struct ModalTools(Vec<String>);
    impl Tools for ModalTools {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.0.push(name.to_owned());
            Err(format!("{VISUAL_STOP}请选择是否恢复工作簿"))
        }
    }
    let mut brain = Script(VecDeque::from([Turn {
        content: String::new(),
        continuation: None,
        calls: vec![
            call("1", "screen_task", json!({"goal":"定位当前工作簿"})),
            call("2", "ui_click", json!({"label":"是"})),
        ],
    }]));
    let mut tools = ModalTools(Vec::new());
    let mut receipts = Vec::new();
    let result = run(
        &mut brain,
        &mut tools,
        "定位工作表",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |kind, text| {
            if kind == "智能体 · 结果" {
                receipts.push(text.to_owned())
            }
        },
    )
    .unwrap_err();
    assert_eq!(tools.0, ["screen_task"]);
    assert!(result.contains("请选择是否恢复工作簿"));
    assert_eq!(receipts, ["工具执行失败：请选择是否恢复工作簿"]);
}

#[test]
fn consecutive_desktop_failures_keep_verified_browser_material() {
    struct FailingDeliveryTools {
        calls: Vec<String>,
    }
    impl Tools for FailingDeliveryTools {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.to_owned());
            match name {
                "browser_search" => Ok(format!(
                    "{}\n窗口观察：以下是当前网页的可访问文字。\n小傅哥的 bugstack 虫洞栈包含 RoadMap 编程路书、Java 数据结构与算法和项目实战资料。",
                    crate::native::BROWSER_SEARCH_READ_MARKER
                )),
                "ui_click" => Err("操作目标无法核实".into()),
                other => panic!("unexpected tool: {other}"),
            }
        }
    }
    struct FailureScript(usize);
    impl Brain for FailureScript {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            Ok(if self.0 == 1 {
                researched_turn("1", "小傅哥 编程资料")
            } else {
                write_turn(
                    &self.0.to_string(),
                    "ui_click",
                    json!({"label": format!("输入框{}", self.0)}),
                )
            })
        }
    }
    let mut brain = FailureScript(0);
    let mut tools = FailingDeliveryTools { calls: vec![] };
    let partial = run(
        &mut brain,
        &mut tools,
        "打开浏览器搜索小傅哥编程资料，之后放到 Codex 输入框里",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .expect("verified page material must survive repeated desktop failures");
    assert!(partial.contains("未完成桌面操作"));
    assert!(partial.contains("连续界面操作无法完成"));
    assert!(partial.contains("RoadMap 编程路书"));
    assert_eq!(tools.calls.len(), 5);
    assert_eq!(tools.calls.iter().filter(|name| *name == "ui_click").count(), 4);
}

#[test]
fn enter_claim_is_judged_per_local_action_clause() {
    assert!(!enter_claim("没有按回车"));
    assert!(!enter_claim("没按下回车"));
    assert!(!enter_claim("没有按下 Enter"));
    assert!(!enter_claim("未按下 Return"));
    assert!(!enter_claim("不是按回车"));
    assert!(!enter_claim("不是按回车，是点击了发送"));
    assert!(!enter_claim("无需按回车"));
    assert!(enter_claim("没有按回车，但按了 Return"));
    assert!(enter_claim("没有按下回车，但按了 Enter"));
    assert!(enter_claim("没有发送，按了 Return"));
    assert!(enter_claim("并已按回车核对"));
    assert!(enter_claim("没有发送，但已按 Enter 确认"));
}

#[test]
fn browser_search_with_page_text_marks_evidence_without_extra_read_prompt() {
    struct MarkerTools {
        calls: Vec<String>,
    }
    impl Tools for MarkerTools {
        fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            self.calls.push(name.into());
            if name == "browser_search" {
                Ok(format!(
                    "{}\n窗口观察：以下是当前网页的可访问文字。\n编程资料与项目文档链接\n已在默认浏览器打开百度搜索页",
                    crate::native::BROWSER_SEARCH_READ_MARKER
                ))
            } else {
                panic!("unexpected tool: {name}")
            }
        }
    }
    struct Checker(usize);
    impl Brain for Checker {
        fn turn(&mut self, messages: &[Value], _: &Value) -> Result<Turn, String> {
            self.0 += 1;
            if self.0 == 1 {
                Ok(Turn {
                    continuation: None,
                    content: String::new(),
                    calls: vec![call("1", "browser_search", json!({"query":"编程资料"}))],
                })
            } else {
                assert!(messages.iter().any(|message| {
                    message["role"] == "tool"
                        && message["content"].as_str().is_some_and(|text| {
                            text.contains("编程资料与项目文档链接")
                                && !text.contains("请用 screen_read 读取当前窗口文字")
                        })
                }));
                Ok(Turn {
                    continuation: None,
                    content: String::new(),
                    calls: vec![call("2", "finish", json!({"summary":"已查阅网页"}))],
                })
            }
        }
    }
    let mut tools = MarkerTools { calls: vec![] };
    let reply = run(
        &mut Checker(0),
        &mut tools,
        "搜索编程资料",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(reply, "已查阅网页");
    assert_eq!(tools.calls, ["browser_search"]);
}

#[test]
fn system_prompt_is_capability_based_and_preserves_codex_identity_guard() {
    assert!(!SYSTEM.contains("7.1 「打开浏览器搜索"));
    assert!(!SYSTEM.contains("7.1 用户要求打开浏览器"));
    assert!(!SYSTEM.contains("结果不存在或列表不完整时再用 screen_task"));
    assert!(!SYSTEM.contains("控件找不到时改用 screen_task"));
    assert!(!SYSTEM.contains("结果不完整时再看屏"));
    assert!(SYSTEM.contains("browser_search") && SYSTEM.contains("自动尝试读取当前页面"));
    assert!(SYSTEM.contains("expected_text 只核验只读 AXStaticText"));
    assert!(SYSTEM.contains("com.openai.codex"));
    assert!(SYSTEM.contains("不得用 Chat、Code 或 Codex Helper"));
    assert!(SYSTEM.contains("ui_type 成功即表示已通过 AXValue 精确读回完整文本"));
    assert!(SYSTEM.contains("不读取 AXTextArea、AXTextField、AXEditable 或受保护字段"));
    assert!(SYSTEM.contains("空静态文字列表不能证明没有编辑区"));
    assert!(SYSTEM.contains("已唯一命名并定位的 AX 目标不得改用视觉坐标猜测"));
    assert!(SYSTEM.contains("默认把当前前台应用画面交给视觉模型"));
    assert!(SYSTEM.contains("稀疏 AX 窗口的一次受护栏约束的视觉恢复"));
    assert!(SYSTEM.contains("只有模型不支持图片或明确需要兼容模式时才传 image=false"));
    assert!(SYSTEM.contains("恢复失败后必须立即停止收口"));
    assert!(SYSTEM.contains("命中 `[BLOCKED_WRITE_PROTECTION]` 后本轮立即停止所有工具，包括观察、研究、写入和 finish"));
    assert!(SYSTEM.contains("由用户处理字段或重新发起任务"));
    assert!(SYSTEM.contains("动作已派发不等于业务完成"));
    assert!(SYSTEM.contains("[BLOCKED_OBSERVATION_INCOMPLETE]"));
    assert!(BROWSER_SYSTEM.contains("只读取只读 AXStaticText"));
    assert!(BROWSER_SYSTEM.contains("空静态文字列表不能证明没有编辑区"));
    assert!(BROWSER_SYSTEM.contains("已唯一命名并定位的 AX 目标不得改用视觉坐标猜测"));
    assert!(
        BROWSER_SYSTEM
            .contains("命中 `[BLOCKED_WRITE_PROTECTION]` 后本轮立即停止所有工具，包括观察、研究、写入和 finish")
    );
    assert!(BROWSER_SYSTEM.contains("由用户处理字段或重新发起任务"));
    assert!(BROWSER_SYSTEM.contains("动作已派发不等于业务完成"));
    assert!(BROWSER_SYSTEM.contains("[BLOCKED_OBSERVATION_INCOMPLETE]"));
}

#[test]
fn repeated_search_or_read_is_not_executed_twice() {
    struct Repeat {
        step: usize,
        seen_note: bool,
    }
    impl Brain for Repeat {
        fn turn(&mut self, messages: &[Value], _: &Value) -> Result<Turn, String> {
            self.step += 1;
            let call = match self.step {
                1 | 2 => call("1", "web_search", json!({"query": "Rust 特点"})),
                _ => {
                    self.seen_note = messages.iter().any(|m| {
                        m["role"] == "tool" && m["content"].as_str().is_some_and(|c| c.contains("未重复执行"))
                    });
                    call("2", "finish", json!({"summary": "已完成"}))
                }
            };
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call],
            })
        }
    }
    let mut brain = Repeat {
        step: 0,
        seen_note: false,
    };
    let mut tools = Fake { calls: vec![] };
    let answer = run(
        &mut brain,
        &mut tools,
        "总结 Rust 的特点",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(answer, "已完成");
    assert!(brain.seen_note);
    assert_eq!(tools.calls, ["web_search"]);
}
