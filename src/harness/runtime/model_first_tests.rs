// [INPUT]: 模拟模型请求。
// [OUTPUT]: 验证正式入口先请求模型决策。
// [POS]: 仅在测试构建中编译，由 harness/runtime.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
struct NoDesktop;
impl Tools for NoDesktop {
    fn call(&mut self, name: &str, _: &Value, _: &Cancel) -> Result<String, String> {
        panic!("unrequested native call before model decision: {name}")
    }
}
struct Clarify {
    turns: usize,
}
impl Brain for Clarify {
    fn turn(&mut self, messages: &[Value], tools: &Value) -> Result<Turn, String> {
        self.turns += 1;
        assert!(messages.iter().all(|m| m["role"] != "tool"));
        let names: Vec<_> = tools
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .collect();
        for name in [
            "calculator_compute",
            "create_excel_chart",
            "create_powerpoint",
            "open_app",
            "finish",
        ] {
            assert!(names.contains(&name), "capability was removed by task keywords: {name}");
        }
        Ok(Turn {
            content: String::new(),
            continuation: None,
            calls: vec![Call {
                id: "clarify".into(),
                name: "finish".into(),
                args: json!({"summary":"请补充目标文件或数据。"}),
            }],
        })
    }
}
#[test]
fn production_loop_asks_the_model_before_every_task_category() {
    for goal in [
        "用任意数据做 Excel 图表",
        "打开 PowerPoint 做个宣传页",
        "打开浏览器搜索天气",
        "用计算器计算 1+2",
        "把搜索结果保存为 Word",
    ] {
        let mut brain = Clarify { turns: 0 };
        let answer = run_report(
            &mut brain,
            &mut NoDesktop,
            goal,
            None,
            &Cancel::default(),
            &mut || None,
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(brain.turns, 1, "{goal}");
        assert!(answer.text.contains("请补充"));
    }
}
