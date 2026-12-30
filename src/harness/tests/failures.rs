// [INPUT]: 模拟失败回执。
// [OUTPUT]: 验证失败缓存、预算与重试边界。
// [POS]: 仅在测试构建中编译，由 harness/tests/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
struct CachedFailureTools {
    calls: Vec<(String, Value)>,
    revision: u64,
    dispatched: bool,
    error: String,
    views: VecDeque<u64>,
}
impl Tools for CachedFailureTools {
    fn view_revision(&self) -> u64 {
        self.revision
    }
    fn last_call_dispatched(&self) -> Option<bool> {
        Some(self.dispatched)
    }
    fn call(&mut self, name: &str, args: &Value, _: &Cancel) -> Result<String, String> {
        self.calls.push((name.into(), args.clone()));
        if let Some(next) = self.views.pop_front() {
            self.revision = next;
        }
        if name == "ui_find" {
            Err(self.error.clone())
        } else {
            Ok("已完成".into())
        }
    }
}

fn cached_failure_run(
    calls: Vec<(&str, Value)>,
    mut tools: CachedFailureTools,
) -> (Result<String, String>, CachedFailureTools, Vec<String>) {
    struct Sequence {
        calls: Vec<(String, Value)>,
        index: usize,
        waited: bool,
        tool_messages: Vec<String>,
    }
    impl Brain for Sequence {
        fn turn(&mut self, messages: &[Value], _: &Value) -> Result<Turn, String> {
            self.tool_messages = messages
                .iter()
                .filter(|m| m["role"] == "tool")
                .filter_map(|m| m["content"].as_str().map(str::to_owned))
                .collect();
            let (name, args) = if let Some(call) = self.calls.get(self.index) {
                call.clone()
            } else if !self.waited {
                self.waited = true;
                ("ui_wait".into(), json!({"reason":"核对失败后的窗口"}))
            } else {
                ("finish".into(), json!({"summary":"已完成"}))
            };
            self.index += 1;
            Ok(Turn {
                content: String::new(),
                continuation: None,
                calls: vec![call(&self.index.to_string(), &name, args)],
            })
        }
    }
    let mut brain = Sequence {
        calls: calls.into_iter().map(|(name, args)| (name.into(), args)).collect(),
        index: 0,
        waited: false,
        tool_messages: vec![],
    };
    let result = run(
        &mut brain,
        &mut tools,
        "打开应用并点击目标",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    );
    (result, tools, brain.tool_messages)
}

#[test]
fn unsubmitted_identical_failure_executes_once() {
    let args = json!({"label":"目标按钮"});
    let tools = CachedFailureTools {
        calls: vec![],
        revision: 1,
        dispatched: false,
        error: "目标不存在".into(),
        views: VecDeque::new(),
    };
    let (result, tools, messages) = cached_failure_run(
        vec![
            ("ui_find", args.clone()),
            ("ui_find", args.clone()),
            ("ui_find", args.clone()),
        ],
        tools,
    );
    assert!(result.is_ok());
    let find_calls = tools.calls.iter().filter(|(name, _)| name == "ui_find").count();
    assert_eq!(find_calls, 1, "identical unsubmitted failure must run once");
    assert!(
        messages
            .iter()
            .any(|text| text.contains("未提交且确定性失败，未重复执行"))
    );
}

#[test]
fn failed_call_cache_respects_arguments_revision_dispatch_and_errors() {
    // Changed arguments are a different signature.
    let tools = CachedFailureTools {
        calls: vec![],
        revision: 1,
        dispatched: false,
        error: "目标不存在".into(),
        views: VecDeque::new(),
    };
    let (result, tools, _) = cached_failure_run(
        vec![("ui_find", json!({"label":"A"})), ("ui_find", json!({"label":"B"}))],
        tools,
    );
    assert!(result.is_ok());
    assert_eq!(tools.calls.iter().filter(|(name, _)| name == "ui_find").count(), 2);

    // A new view revision invalidates the cached failure.
    let tools = CachedFailureTools {
        calls: vec![],
        revision: 1,
        dispatched: false,
        error: "目标不存在".into(),
        views: VecDeque::from([2]),
    };
    let (result, tools, _) = cached_failure_run(
        vec![("ui_find", json!({"label":"A"})), ("ui_find", json!({"label":"A"}))],
        tools,
    );
    assert!(result.is_ok());
    assert_eq!(tools.calls.iter().filter(|(name, _)| name == "ui_find").count(), 2);

    // A dispatched failure stays eligible for a safety check and is never
    // cached as a deterministic no-op.
    let delegating = CachedFailureTools {
        calls: vec![],
        revision: 1,
        dispatched: true,
        error: "动作已提交但读回失败".into(),
        views: VecDeque::new(),
    };
    let error = delegating.error.clone();
    let (result, tools, messages) = cached_failure_run(
        vec![("ui_find", json!({"label":"A"})), ("ui_find", json!({"label":"A"}))],
        delegating,
    );
    assert!(result.is_ok());
    assert_eq!(tools.calls.iter().filter(|(name, _)| name == "ui_find").count(), 2);
    assert!(
        !messages
            .iter()
            .any(|text| text.contains(&error) && text.contains("未重复执行"))
    );

    let mut cache = FailedCallCache::default();
    cache.record("ui_find", &json!({"label":"A"}), 1, "目标不存在");
    assert!(cache.find("ui_find", &json!({"label":"A"}), 1).is_some());
    cache.clear("ui_find", &json!({"label":"A"}));
    assert!(cache.find("ui_find", &json!({"label":"A"}), 1).is_none());
}

#[test]
fn failed_call_cache_ignores_capability_state_and_unknown_dispatch() {
    assert!(!cacheable_unsubmitted_failure("[BLOCKED_PERMISSION_AX] 权限不足"));
    assert!(!cacheable_unsubmitted_failure("已取消"));
    assert!(!cacheable_unsubmitted_failure("旧意图已更新"));
    assert!(!cacheable_unsubmitted_failure("上一步动作结果待核实，本步未执行"));
    assert!(cacheable_unsubmitted_failure("目标不存在"));

    // Older Tools implementations return None instead of claiming that a
    // call did not cross a mutation boundary.
    struct Legacy;
    impl Tools for Legacy {
        fn call(&mut self, _: &str, _: &Value, _: &Cancel) -> Result<String, String> {
            Ok("ok".into())
        }
    }
    assert_eq!(Legacy.last_call_dispatched(), None);
}

#[test]
fn failed_call_cache_is_bounded_to_64_entries() {
    let mut cache = FailedCallCache::default();
    for index in 0..(FAILED_CALL_CACHE_LIMIT + 10) {
        cache.record("ui_find", &json!({"label":format!("目标{index}")}), 1, "目标不存在");
    }
    assert_eq!(cache.entries.len(), FAILED_CALL_CACHE_LIMIT);
    assert!(cache.find("ui_find", &json!({"label":"目标0"}), 1).is_none());
    assert!(cache.find("ui_find", &json!({"label":"目标73"}), 1).is_some());
}

#[test]
fn budget_exhaustion_wraps_up_partial_answer() {
    struct Endless {
        count: usize,
        notes: String,
    }
    impl Brain for Endless {
        fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
            self.count += 1;
            Ok(Turn {
                continuation: None,
                content: String::new(),
                calls: vec![call(
                    &self.count.to_string(),
                    "web_search",
                    json!({"query": format!("主题{}", self.count)}),
                )],
            })
        }
        fn wrap_up(&mut self, goal: &str, notes: &str) -> Result<String, String> {
            assert!(goal.contains("测试"));
            self.notes = notes.to_owned();
            Ok("根据已有记录：尚未获得可确认的数据。".into())
        }
    }
    let mut brain = Endless {
        count: 0,
        notes: String::new(),
    };
    let mut tools = Fake { calls: vec![] };
    let answer = run(
        &mut brain,
        &mut tools,
        "帮我了解测试主题的最新数据",
        None,
        &Cancel::default(),
        &mut || None,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(answer, "根据已有记录：尚未获得可确认的数据。");
    assert_eq!(brain.count, MAX_STEPS);
    assert!(brain.notes.contains("工具结果") && brain.notes.contains("主题"));
}
