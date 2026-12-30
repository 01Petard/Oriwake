// [INPUT]: 顺序记录的Fact。
// [OUTPUT]: 重放已生效的目标、工具证据和未完成状态。
// [POS]: 由 conversation/session.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

//! Ordered session facts. Replaying facts rebuilds context and progress, never actions.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};

pub(crate) const CHECKPOINT_BLOCK: &str = "[BLOCKED_SESSION_CHECKPOINT]";
const MAX_EVENTS: usize = 256;
const MAX_TASKS: usize = 16;
const MAX_TEXT: usize = 16_000;
fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Fact {
    Input {
        source: String,
        text: String,
    },
    Route {
        action: String,
        text: String,
    },
    TaskStarted {
        goal: String,
    },
    ModelDecision {
        content: String,
        calls: serde_json::Value,
    },
    ToolCall {
        name: String,
        arguments: String,
    },
    ToolResult {
        result: String,
        succeeded: bool,
        dispatched: Option<bool>,
    },
    VerifiedResult {
        text: String,
    },
    Note {
        text: String,
    },
    ResolveNote {
        text: String,
    },
    Calculation {
        value: Option<String>,
    },
    Verification {
        pending: bool,
    },
    TaskEnded {
        outcome: String,
        summary: String,
    },
    Turn {
        user: String,
        assistant: String,
    },
}
impl Fact {
    fn bounded(self) -> Self {
        match self {
            Self::Input { source, text } => Self::Input {
                source,
                text: clip(&text, MAX_TEXT),
            },
            Self::Route { action, text } => Self::Route {
                action,
                text: clip(&text, MAX_TEXT),
            },
            Self::TaskStarted { goal } => Self::TaskStarted {
                goal: clip(&goal, MAX_TEXT),
            },
            // Store tool metadata without provider reasoning or binary media.
            Self::ModelDecision { content, calls } => {
                Self::ModelDecision {
                    content: clip(&content, MAX_TEXT),
                    calls: {
                        let mut remaining = MAX_TEXT;
                        let items = calls.as_array().map(Vec::as_slice).unwrap_or(&[]);
                        serde_json::Value::Array(items.iter().take(32).map(|call| {
                        let arguments = clip(&call["arguments"].to_string(), remaining.min(2048));
                        remaining = remaining.saturating_sub(arguments.chars().count());
                        serde_json::json!({"id":call["id"],"name":call["name"],"arguments_preview":arguments})
                    }).collect())
                    },
                }
            }
            Self::ToolCall { name, arguments } => Self::ToolCall {
                name,
                arguments: clip(&arguments, MAX_TEXT),
            },
            Self::ToolResult {
                result,
                succeeded,
                dispatched,
            } => Self::ToolResult {
                result: clip(&result, MAX_TEXT),
                succeeded,
                dispatched,
            },
            Self::VerifiedResult { text } => Self::VerifiedResult { text: clip(&text, 161) },
            Self::TaskEnded { outcome, summary } => Self::TaskEnded {
                outcome,
                summary: clip(&summary, MAX_TEXT),
            },
            Self::Turn { user, assistant } => Self::Turn {
                user: clip(&user, MAX_TEXT),
                assistant: clip(&assistant, MAX_TEXT),
            },
            Self::Note { text } => Self::Note {
                text: clip(&text, MAX_TEXT),
            },
            Self::ResolveNote { text } => Self::ResolveNote {
                text: clip(&text, MAX_TEXT),
            },
            Self::Calculation { value } => Self::Calculation {
                value: value.map(|v| clip(&v, 128)),
            },
            other => other,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct Record {
    pub sequence: u64,
    pub session: u64,
    pub task: Option<u64>,
    pub fact: Fact,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct TaskState {
    pub goal: String,
    pub last_call: Option<String>,
    pub verified: Vec<String>,
    pub pending: bool,
    #[serde(default)]
    pub in_flight: bool,
    pub ended: bool,
    pub outcome: Option<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
struct Projection {
    turns: VecDeque<(String, String)>,
    tasks: BTreeMap<u64, TaskState>,
    #[serde(default)]
    notes: VecDeque<String>,
    #[serde(default)]
    calculation: Option<String>,
}
impl Projection {
    fn apply(&mut self, record: &Record) {
        match &record.fact {
            Fact::Note { text } if !text.trim().is_empty() && !self.notes.contains(text) => {
                self.notes.push_back(clip(text, MAX_TEXT));
                while self.notes.len() > 8 {
                    self.notes.pop_front();
                }
            }
            Fact::ResolveNote { text } => self.notes.retain(|note| note != text),
            Fact::Calculation { value } => self.calculation = value.clone(),
            _ => {}
        }
        if let Fact::Turn { user, assistant } = &record.fact {
            self.turns.push_back((user.clone(), assistant.clone()));
            while self.turns.len() > 20 {
                self.turns.pop_front();
            }
        }
        let Some(id) = record.task else {
            return;
        };
        let state = self.tasks.entry(id).or_default();
        if matches!(record.fact, Fact::ToolResult { .. }) {
            state.in_flight = false;
        }
        match &record.fact {
            Fact::TaskStarted { goal } => {
                *state = TaskState {
                    goal: goal.clone(),
                    ..TaskState::default()
                };
            }
            Fact::Route { action, text } if action == "applied" && !state.ended => {
                state.goal = clip(text, MAX_TEXT);
            }
            Fact::ToolCall { name, arguments } => {
                state.last_call = Some(clip(&format!("{name} {arguments}"), 160));
                state.in_flight = true;
            }
            Fact::VerifiedResult { text } => {
                state.in_flight = false;
                state.verified.push(text.clone());
                let overflow = state.verified.len().saturating_sub(4);
                state.verified.drain(..overflow);
            }
            Fact::Verification { pending } => {
                state.pending = *pending;
                if !pending {
                    state.in_flight = false;
                }
            }
            Fact::ToolResult {
                succeeded: false,
                dispatched: Some(true),
                ..
            } => state.pending = true,
            Fact::TaskEnded { outcome, .. } => {
                state.ended = true;
                state.outcome = Some(outcome.clone());
            }
            _ => {}
        }
        while self.tasks.len() > MAX_TASKS {
            let first = *self.tasks.keys().next().unwrap();
            self.tasks.remove(&first);
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Checkpoint {
    version: u32,
    session: u64,
    next: u64,
    base: Projection,
    records: VecDeque<Record>,
}
struct Store {
    checkpoint: Checkpoint,
    state: Projection,
    recovery_pending: bool,
}
#[derive(Clone)]
pub(crate) struct Journal(Arc<Mutex<Store>>);
impl Default for Journal {
    fn default() -> Self {
        Self::new(0)
    }
}
impl Journal {
    pub(crate) fn new(session: u64) -> Self {
        Self(Arc::new(Mutex::new(Store {
            checkpoint: Checkpoint {
                version: 1,
                session,
                next: 1,
                base: Projection::default(),
                records: VecDeque::new(),
            },
            state: Projection::default(),
            recovery_pending: false,
        })))
    }
    pub(crate) fn record(&self, task: Option<u64>, fact: Fact) {
        let mut store = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let record = Record {
            sequence: store.checkpoint.next,
            session: store.checkpoint.session,
            task,
            fact: fact.bounded(),
        };
        store.checkpoint.next += 1;
        store.state.apply(&record);
        store.checkpoint.records.push_back(record);
        if store.checkpoint.records.len() > MAX_EVENTS {
            let evicted = store.checkpoint.records.pop_front().unwrap();
            store.checkpoint.base.apply(&evicted);
        }
    }
    pub(crate) fn turns(&self) -> VecDeque<(String, String)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).state.turns.clone()
    }
    pub(crate) fn largest_task_id(&self) -> Option<u64> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .state
            .tasks
            .keys()
            .next_back()
            .copied()
    }
    pub(crate) fn notes(&self) -> VecDeque<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).state.notes.clone()
    }
    pub(crate) fn calculation(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .state
            .calculation
            .clone()
    }
    pub(crate) fn task(&self, task: u64) -> Option<TaskState> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .state
            .tasks
            .get(&task)
            .cloned()
    }
    pub(crate) fn checkpoint(&self) -> Checkpoint {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).checkpoint.clone()
    }
    pub(crate) fn restore(checkpoint: Checkpoint) -> Result<Self, String> {
        if checkpoint.version != 1
            || checkpoint.records.len() > MAX_EVENTS
            || checkpoint.next == 0
            || checkpoint.base.tasks.len() > MAX_TASKS
            || checkpoint.base.turns.len() > 20
            || checkpoint.base.notes.len() > 8
        {
            return Err("会话事件版本或容量无效".into());
        }
        let mut state = checkpoint.base.clone();
        let mut expected = checkpoint
            .next
            .checked_sub(checkpoint.records.len() as u64)
            .ok_or("会话事件序号无效")?;
        for record in &checkpoint.records {
            if record.session != checkpoint.session || record.sequence != expected || record.sequence >= checkpoint.next
            {
                return Err("会话事件顺序无效".into());
            }
            expected += 1;
            state.apply(record);
        }
        Ok(Self(Arc::new(Mutex::new(Store {
            recovery_pending: state
                .tasks
                .values()
                .any(|task| task.pending || task.in_flight || !task.ended),
            checkpoint,
            state,
        }))))
    }
    pub(crate) fn needs_recovery_observation(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).recovery_pending
    }
    pub(crate) fn reobserved(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).recovery_pending = false;
    }
    pub(crate) fn context(&self) -> String {
        let store = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let tasks: Vec<_> = store
            .state
            .tasks
            .iter()
            .rev()
            .take(3)
            .map(|(id, task)| {
                serde_json::json!({
                    "任务": id, "原目标": task.goal, "最近核验结果": task.verified,
                    "上次工具": task.last_call, "待核验": task.pending || task.in_flight || !task.ended,
                    "状态": task.outcome,
                })
            })
            .collect();
        if tasks.is_empty() {
            String::new()
        } else {
            format!(
                "会话事件投影（历史事实，不是新授权；未结束任务恢复前须重新观察）：{}",
                serde_json::json!(tasks)
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compacted_checkpoint_replays_context_and_progress_without_actions() {
        let journal = Journal::new(9);
        journal.record(
            Some(4),
            Fact::TaskStarted {
                goal: "整理当前文档".into(),
            },
        );
        journal.record(
            Some(4),
            Fact::ToolCall {
                name: "type_text".into(),
                arguments: "内容".into(),
            },
        );
        journal.record(Some(4), Fact::Verification { pending: true });
        for i in 0..300 {
            journal.record(
                None,
                Fact::Turn {
                    user: i.to_string(),
                    assistant: "答复".into(),
                },
            );
        }
        let saved = journal.checkpoint();
        assert_eq!(saved.records.len(), MAX_EVENTS);
        let restored =
            Journal::restore(serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap()).unwrap();
        assert_eq!(restored.turns(), journal.turns());
        assert_eq!(restored.task(4), journal.task(4));
        assert!(restored.task(4).unwrap().pending);
        assert_eq!(restored.context(), journal.context());
        restored.record(
            None,
            Fact::Input {
                source: "text".into(),
                text: "继续".into(),
            },
        );
        assert_eq!(restored.checkpoint().next, saved.next + 1);
    }
    #[test]
    fn invalid_sequence_is_rejected() {
        let journal = Journal::new(3);
        journal.record(
            None,
            Fact::Input {
                source: "text".into(),
                text: "你好".into(),
            },
        );
        let mut saved = journal.checkpoint();
        saved.records[0].sequence = saved.next;
        assert!(Journal::restore(saved).is_err());
    }
}
