// [INPUT]: 模型轮次和工具回执。
// [OUTPUT]: 定义Brain、Tools及验收记录器。
// [POS]: 由 harness/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Provider-independent model and computer capability contracts.
use super::*;

pub trait Brain {
    fn turn(&mut self, messages: &[Value], tools: &Value) -> Result<Turn, String>;
    fn turn_scoped(&mut self, messages: &[Value], tools: &Value, scope: &Cancel) -> Result<Turn, String> {
        scope.check()?;
        self.turn(messages, tools)
    }
    // Last-resort plain answer without tools after the step budget is spent.
    fn wrap_up(&mut self, _goal: &str, _notes: &str) -> Result<String, String> {
        Err("无法整理已有结果".into())
    }
    fn wrap_up_scoped(&mut self, goal: &str, notes: &str, scope: &Cancel) -> Result<String, String> {
        scope.check()?;
        self.wrap_up(goal, notes)
    }
}

pub trait Tools {
    fn view_revision(&self) -> u64 {
        0
    }
    fn needs_verification(&self) -> bool {
        false
    }
    fn intent_changed(&mut self, _may_have_mutated: bool) {}
    fn before_model(&mut self, _scope: &Cancel) {}
    fn after_model(&mut self) {}
    // Some(false) means the tool returned without crossing its native
    // mutation boundary. None keeps older/mock tools on the legacy path.
    fn last_call_dispatched(&self) -> Option<bool> {
        None
    }
    fn call(&mut self, name: &str, args: &Value, cancel: &Cancel) -> Result<String, String>;
}

/// Records provider-neutral decisions and receipts into the Session journal.
/// Provider continuation/reasoning and binary screen/audio payloads are excluded.
pub(crate) struct RecordedBrain<'a, B> {
    pub inner: &'a mut B,
    pub journal: crate::conversation::session::events::Journal,
    pub task: u64,
}
impl<B: Brain> RecordedBrain<'_, B> {
    fn record(&self, turn: &Turn) {
        self.journal.record(
            Some(self.task),
            crate::conversation::session::events::Fact::ModelDecision {
                content: turn.content.clone(),
                calls: json!(
                    turn.calls
                        .iter()
                        .map(|call| json!({"id":call.id,"name":call.name,"arguments":call.args}))
                        .collect::<Vec<_>>()
                ),
            },
        );
    }
}
impl<B: Brain> Brain for RecordedBrain<'_, B> {
    fn turn(&mut self, messages: &[Value], tools: &Value) -> Result<Turn, String> {
        let result = self.inner.turn(messages, tools);
        if let Ok(turn) = &result {
            self.record(turn);
        }
        result
    }
    fn turn_scoped(&mut self, messages: &[Value], tools: &Value, scope: &Cancel) -> Result<Turn, String> {
        let result = self.inner.turn_scoped(messages, tools, scope);
        if let Ok(turn) = &result {
            self.record(turn);
        }
        result
    }
    fn wrap_up_scoped(&mut self, goal: &str, notes: &str, scope: &Cancel) -> Result<String, String> {
        self.inner.wrap_up_scoped(goal, notes, scope)
    }
}
pub(crate) struct RecordedTools<'a, T> {
    pub flush: Option<&'a mut dyn FnMut(&Cancel) -> Result<(), String>>,
    pub dispatched: Option<bool>,
    pub inner: &'a mut T,
    pub journal: crate::conversation::session::events::Journal,
    pub task: u64,
}
impl<T: Tools> Tools for RecordedTools<'_, T> {
    fn view_revision(&self) -> u64 {
        self.inner.view_revision()
    }
    fn needs_verification(&self) -> bool {
        self.inner.needs_verification()
    }
    fn intent_changed(&mut self, may_have_mutated: bool) {
        self.inner.intent_changed(may_have_mutated);
    }
    fn before_model(&mut self, scope: &Cancel) {
        self.inner.before_model(scope);
    }
    fn after_model(&mut self) {
        self.inner.after_model();
    }
    fn last_call_dispatched(&self) -> Option<bool> {
        self.dispatched
    }
    fn call(&mut self, name: &str, args: &Value, cancel: &Cancel) -> Result<String, String> {
        use crate::conversation::session::events::Fact;
        self.journal.record(
            Some(self.task),
            Fact::ToolCall {
                name: name.into(),
                arguments: args.to_string(),
            },
        );
        self.dispatched = Some(false);
        if let Some(flush) = &mut self.flush {
            if let Err(error) = flush(cancel) {
                let error = if cancel.check().is_err() {
                    error
                } else {
                    format!("{} {error}", crate::conversation::session::events::CHECKPOINT_BLOCK)
                };
                self.journal.record(
                    Some(self.task),
                    Fact::ToolResult {
                        result: error.clone(),
                        succeeded: false,
                        dispatched: Some(false),
                    },
                );
                return Err(error);
            }
        }
        let result = self.inner.call(name, args, cancel);
        self.dispatched = self.inner.last_call_dispatched();
        self.journal.record(
            Some(self.task),
            Fact::ToolResult {
                result: result.as_ref().map_or_else(|e| e.clone(), |r| r.clone()),
                succeeded: result.is_ok(),
                dispatched: self.inner.last_call_dispatched(),
            },
        );
        self.journal.record(
            Some(self.task),
            Fact::Verification {
                pending: self.inner.needs_verification(),
            },
        );
        result
    }
}

#[cfg(test)]
mod recording_tests {
    use super::*;
    #[test]
    fn failed_checkpoint_prevents_tool_dispatch_and_does_not_reuse_previous_receipt() {
        struct Native(usize);
        impl Tools for Native {
            fn call(&mut self, _: &str, _: &Value, _: &Cancel) -> Result<String, String> {
                self.0 += 1;
                Ok("不应执行".into())
            }
            fn last_call_dispatched(&self) -> Option<bool> {
                Some(true)
            }
        }
        let mut native = Native(0);
        let journal = crate::conversation::session::events::Journal::new(8);
        let mut refuse = |_: &Cancel| Err("检查点写入失败".to_owned());
        let mut tools = RecordedTools {
            inner: &mut native,
            journal: journal.clone(),
            task: 3,
            flush: Some(&mut refuse),
            dispatched: Some(true),
        };
        assert!(
            tools
                .call("type_text", &json!({"text":"草稿"}), &Cancel::default())
                .is_err()
        );
        assert_eq!(tools.last_call_dispatched(), Some(false));
        assert!(!journal.task(3).unwrap().in_flight);
        assert_eq!(native.0, 0);
    }
    #[test]
    fn journal_records_model_decisions_without_provider_private_continuation() {
        struct Model;
        impl Brain for Model {
            fn turn(&mut self, _: &[Value], _: &Value) -> Result<Turn, String> {
                Ok(Turn {
                    content: "正在读取".into(),
                    continuation: Some("PROVIDER_PRIVATE_CONTINUATION".into()),
                    calls: vec![Call {
                        id: "1".into(),
                        name: "screen_read".into(),
                        args: json!({}),
                    }],
                })
            }
        }
        let journal = crate::conversation::session::events::Journal::new(2);
        let mut model = Model;
        let mut brain = RecordedBrain {
            inner: &mut model,
            journal: journal.clone(),
            task: 7,
        };
        brain.turn(&[], &json!([])).unwrap();
        let saved = serde_json::to_string(&journal.checkpoint()).unwrap();
        assert!(saved.contains("screen_read"));
        assert!(!saved.contains("PROVIDER_PRIVATE_CONTINUATION"));
    }
}
