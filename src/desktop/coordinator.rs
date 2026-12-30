// [INPUT]: 会话、任务及意图版本。
// [OUTPUT]: 串行化目标修订、分流等待与动作提交。
// [POS]: 由 task::Cancel 共享门控状态。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_TASK_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_INTENT_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_SNAPSHOT_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_ACTION_ID: AtomicU64 = AtomicU64::new(1);

macro_rules! identity {
    ($name:ident, $next:ident) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub struct $name(u64);

        impl $name {
            pub fn new() -> Option<Self> {
                let value = $next.fetch_add(1, Ordering::Relaxed);
                (value != 0 && value != u64::MAX).then_some(Self(value))
            }

            #[allow(dead_code)]
            pub fn get(self) -> u64 {
                self.0
            }

            pub fn is_valid(self) -> bool {
                self.0 != 0
            }
        }
    };
}

identity!(SessionId, NEXT_SESSION_ID);
identity!(TaskId, NEXT_TASK_ID);
identity!(IntentId, NEXT_INTENT_ID);
identity!(SnapshotId, NEXT_SNAPSHOT_ID);
identity!(ActionId, NEXT_ACTION_ID);

impl SessionId {
    pub fn next() -> Self {
        Self::new().expect("session identity space exhausted")
    }
}

impl TaskId {
    pub(crate) fn reserve_after(value: u64) -> Result<(), String> {
        let next = value
            .checked_add(1)
            .filter(|next| *next < u64::MAX)
            .ok_or("历史任务编号超出可恢复范围")?;
        NEXT_TASK_ID.fetch_max(next, Ordering::Relaxed);
        Ok(())
    }
    pub fn next() -> Self {
        Self::new().expect("task identity space exhausted")
    }
}

impl IntentId {
    pub fn next() -> Self {
        Self::new().expect("intent identity space exhausted")
    }
}

impl SnapshotId {
    pub fn next() -> Self {
        Self::new().expect("snapshot identity space exhausted")
    }
}

impl ActionId {
    pub fn next() -> Self {
        Self::new().expect("action identity space exhausted")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ObservationSnapshot {
    pub id: SnapshotId,
    pub session: SessionId,
    pub task: TaskId,
    pub intent: IntentId,
    pub revision: u64,
}

impl ObservationSnapshot {
    pub fn new(session: SessionId, task: TaskId, intent: IntentId, revision: u64) -> Self {
        Self {
            id: SnapshotId::next(),
            session,
            task,
            intent,
            revision,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.id.is_valid()
            && self.session.is_valid()
            && self.task.is_valid()
            && self.intent.is_valid()
            && self.revision != 0
    }
}

pub(crate) const STALE_OBSERVATION: &str =
    "[STALE_OBSERVATION] 窗口或焦点观察已失效，本步未提交。请重新观察后再决定动作";

#[derive(Clone, Copy)]
pub(crate) struct ObservationChange {
    pub reason: &'static str,
    pub at: Instant,
}

#[derive(Default)]
pub(crate) struct ObservationChanges(Mutex<(u64, Option<ObservationChange>)>);

impl ObservationChanges {
    fn current(&self) -> MutexGuard<'_, (u64, Option<ObservationChange>)> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn invalidate(&self, reason: &'static str) {
        let mut current = self.current();
        current.0 += 1;
        current.1 = Some(ObservationChange {
            reason,
            at: Instant::now(),
        });
    }

    pub fn permit(self: &Arc<Self>, snapshot: ObservationSnapshot, sampled_at: Instant) -> ObservationPermit {
        let current = self.current();
        // A new model request can reuse a snapshot only if it predates no
        // invalidation. Never re-arm the same snapshot after a focus round trip.
        let generation = if current.1.is_some_and(|change| change.at >= sampled_at) {
            current.0 - 1
        } else {
            current.0
        };
        ObservationPermit {
            snapshot,
            changes: self.clone(),
            generation,
        }
    }
}

#[derive(Clone)]
pub(crate) struct ObservationPermit {
    pub snapshot: ObservationSnapshot,
    changes: Arc<ObservationChanges>,
    generation: u64,
}

impl ObservationPermit {
    pub fn invalidated_by(&self) -> Option<ObservationChange> {
        let current = self.changes.current();
        (current.0 != self.generation).then_some(current.1).flatten()
    }

    fn check(&self, snapshot: Option<ObservationSnapshot>) -> Result<(), String> {
        if snapshot != Some(self.snapshot) || self.invalidated_by().is_some() {
            return Err(STALE_OBSERVATION.into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionTicket {
    pub action: ActionId,
    pub session: SessionId,
    pub task: TaskId,
    pub intent: IntentId,
    pub generation: u64,
    pub snapshot: Option<ObservationSnapshot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionLease {
    Owned(ActionTicket),
    Borrowed(ActionTicket),
}

impl ActionLease {
    pub fn ticket(self) -> ActionTicket {
        match self {
            Self::Owned(ticket) | Self::Borrowed(ticket) => ticket,
        }
    }

    pub fn is_owned(self) -> bool {
        matches!(self, Self::Owned(_))
    }
}

impl ActionTicket {
    pub fn new(
        session: SessionId,
        task: TaskId,
        intent: IntentId,
        generation: u64,
        snapshot: Option<ObservationSnapshot>,
    ) -> Self {
        Self {
            action: ActionId::next(),
            session,
            task,
            intent,
            generation,
            snapshot,
        }
    }

    pub fn current(session: SessionId, task: TaskId, intent: IntentId) -> Self {
        Self {
            action: ActionId::default(),
            session,
            task,
            intent,
            generation: 0,
            snapshot: None,
        }
    }

    pub fn matches_identity(&self, session: SessionId, task: TaskId) -> bool {
        self.action.is_valid()
            && self.session == session
            && self.task == task
            && self.intent.is_valid()
            && self.generation != 0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActionOutcome {
    #[default]
    Unsubmitted,
    Succeeded,
    Failed,
    Unknown,
}

impl ActionOutcome {
    pub fn is_terminal(self) -> bool {
        self != Self::Unsubmitted
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionReceipt {
    pub ticket: ActionTicket,
    pub outcome: ActionOutcome,
}

impl ActionReceipt {
    pub fn terminal(ticket: ActionTicket, succeeded: bool) -> Self {
        Self {
            ticket,
            outcome: if succeeded {
                ActionOutcome::Succeeded
            } else {
                ActionOutcome::Failed
            },
        }
    }

    pub fn unknown(ticket: ActionTicket) -> Self {
        Self {
            ticket,
            outcome: ActionOutcome::Unknown,
        }
    }
}

#[derive(Clone, Copy)]
struct ActiveAction {
    ticket: ActionTicket,
    dispatched: bool,
}

#[derive(Clone)]
struct GateState {
    session: SessionId,
    task: TaskId,
    intent: IntentId,
    generation: u64,
    revision: u64,
    routing: bool,
    stopped: bool,
    finished: bool,
    unknown: bool,
    snapshot: Option<ObservationSnapshot>,
    current: Option<ActiveAction>,
    observation_permit: Option<ObservationPermit>,
    // Every issued-but-not-terminal action ticket. Entries for unsubmitted
    // actions survive stop/revise so a native boundary that was already in
    // flight can still report the irreversible dispatch fact before returning.
    pending: HashMap<ActionId, ActionTicket>,
    last_action: Option<ActionId>,
    last_receipt: Option<ActionReceipt>,
    last_dispatched: bool,
    // Monotonic count of native dispatch boundaries. A compound action keeps
    // one ticket and receipt but may cross multiple boundaries. Per-step
    // checkpoints distinguish each boundary from the preceding one.
    dispatch_seq: u64,
}

impl GateState {
    fn identified(session: SessionId, task: TaskId, intent: IntentId) -> Self {
        Self {
            session,
            task,
            intent,
            // Generation zero is reserved for an invalid/unissued ticket.
            generation: 1,
            revision: 1,
            routing: false,
            stopped: false,
            finished: false,
            unknown: false,
            snapshot: None,
            current: None,
            observation_permit: None,
            pending: HashMap::new(),
            last_action: None,
            last_receipt: None,
            last_dispatched: false,
            dispatch_seq: 0,
        }
    }

    fn lifecycle_error(&self) -> Option<String> {
        if self.stopped {
            Some("已取消".into())
        } else if self.finished {
            Some("意图已更新".into())
        } else {
            None
        }
    }

    fn write_error(&self) -> Option<String> {
        self.lifecycle_error()
            .or_else(|| self.routing.then(|| "正在确认用户意图，未提交动作".to_owned()))
            .or_else(|| self.unknown.then(|| "上次操作结果待核对，已停止".to_owned()))
    }

    fn identity_matches(&self, ticket: ActionTicket) -> bool {
        ticket.matches_identity(self.session, self.task)
            && ticket.intent == self.intent
            && ticket.generation == self.generation
    }

    fn snapshot_identity_matches(&self, snapshot: ObservationSnapshot) -> bool {
        snapshot.is_valid()
            && snapshot.session == self.session
            && snapshot.task == self.task
            && snapshot.intent == self.intent
            && snapshot.revision == self.revision
            && !self.stopped
            && !self.finished
    }

    fn normalize_unresolved_dispatch(&mut self) {
        // The observation that authorized an unresolved native boundary is no
        // longer safe to reuse, whether or not that boundary was committed.
        self.snapshot = None;
        self.observation_permit = None;
        let Some(active) = self.current.as_mut() else {
            return;
        };
        if !active.dispatched {
            let receipt = ActionReceipt::terminal(active.ticket, false);
            let action = active.ticket.action;
            self.pending.remove(&action);
            self.current = None;
            self.last_action = Some(action);
            self.last_receipt = Some(receipt);
            self.last_dispatched = false;
            return;
        }
        active.dispatched = true;
        self.unknown = true;
        let receipt = ActionReceipt::unknown(active.ticket);
        let action = active.ticket.action;
        self.current = None;
        self.pending.remove(&action);
        self.last_action = Some(action);
        self.last_receipt = Some(receipt);
        self.last_dispatched = true;
    }
}

#[derive(Clone)]
pub struct CommitGate {
    state: Arc<Mutex<GateState>>,
    routed: Arc<std::sync::Condvar>,
}

impl Default for CommitGate {
    fn default() -> Self {
        Self::identified(SessionId::next(), TaskId::next(), IntentId::next())
    }
}

impl CommitGate {
    pub fn identified(session: SessionId, task: TaskId, intent: IntentId) -> Self {
        Self {
            routed: Arc::default(),
            state: Arc::new(Mutex::new(GateState::identified(session, task, intent))),
        }
    }

    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn session_id(&self) -> SessionId {
        self.lock().session
    }

    pub fn task_id(&self) -> TaskId {
        self.lock().task
    }

    pub fn intent_id(&self) -> IntentId {
        self.lock().intent
    }

    pub fn revision(&self) -> u64 {
        self.lock().revision
    }

    pub fn record_snapshot(&self, snapshot: ObservationSnapshot) -> Result<(), String> {
        let mut state = self.lock();
        if let Some(error) = state.lifecycle_error() {
            return Err(error);
        }
        if !state.snapshot_identity_matches(snapshot) {
            return Err("观察已过期".into());
        }
        state.snapshot = Some(snapshot);
        Ok(())
    }

    #[cfg(test)]
    pub fn current_snapshot(&self) -> Option<ObservationSnapshot> {
        self.lock().snapshot
    }

    pub fn snapshot_is_current(&self, snapshot: ObservationSnapshot) -> Result<bool, String> {
        let state = self.lock();
        if let Some(error) = state.lifecycle_error() {
            return Err(error);
        }
        if !state.snapshot_identity_matches(snapshot) {
            return Err("观察已过期".into());
        }
        Ok(state.snapshot.is_some_and(|current| current.id == snapshot.id))
    }

    pub fn stop(&self) {
        let mut state = self.lock();
        state.stopped = true;
        self.routed.notify_all();
        state.normalize_unresolved_dispatch();
    }

    pub fn is_stopped(&self) -> bool {
        self.lock().stopped
    }

    pub fn is_unknown(&self) -> bool {
        self.lock().unknown
    }

    #[cfg(test)]
    pub fn was_dispatched(&self) -> bool {
        let state = self.lock();
        match state.current {
            Some(action) => action.dispatched,
            None => state.last_dispatched,
        }
    }

    pub fn dispatch_checkpoint(&self) -> u64 {
        self.lock().dispatch_seq
    }

    pub fn dispatched_since(&self, checkpoint: u64) -> bool {
        self.lock().dispatch_seq > checkpoint
    }

    pub fn current_dispatched(&self) -> bool {
        self.lock().current.is_some_and(|action| action.dispatched)
    }

    // Correction and completion share one linearization word. Exactly one can
    // win, even when they arrive on different threads at the same instant.
    pub fn set_routing(&self, held: bool) {
        self.lock().routing = held;
        self.routed.notify_all();
    }
    // 仅任务线程等待；主线程继续接收控制指令和写入回执。
    pub fn wait_for_route(&self) {
        let mut state = self.lock();
        while state.routing && !state.stopped && !state.finished {
            state = self.routed.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
    pub fn revise(&self) -> bool {
        self.publish_revision(|| true)
    }
    // 持锁期间只允许往无界通道发送，禁止等待 UI 或再次访问 gate。
    pub fn publish_revision(&self, publish: impl FnOnce() -> bool) -> bool {
        let mut state = self.lock();
        if state.stopped || state.finished || !publish() {
            return false;
        }
        state.generation = state.generation.saturating_add(1);
        state.revision = state.revision.saturating_add(1);
        state.intent = IntentId::next();
        state.snapshot = None;
        state.normalize_unresolved_dispatch();
        true
    }

    fn lifecycle_scope_error(state: &GateState, expected_revision: Option<u64>) -> Option<String> {
        if state.stopped {
            Some("已取消".into())
        } else if state.finished {
            Some("意图已更新".into())
        } else if expected_revision.is_some_and(|expected| expected != state.revision) {
            Some("意图已更新".into())
        } else {
            None
        }
    }

    fn write_scope_error(state: &GateState, expected_revision: Option<u64>) -> Option<String> {
        Self::lifecycle_scope_error(state, expected_revision)
            .or_else(|| state.routing.then(|| "正在确认用户意图，未提交动作".to_owned()))
            .or_else(|| state.unknown.then(|| "上次操作结果待核对，已停止".to_owned()))
    }

    // Starting a fresh tool plan retires the previous action's dispatch
    // report. It is only legal after that action has reached a terminal
    // receipt and no uncertain native boundary remains.
    #[cfg(test)]
    pub fn begin_plan(&self) -> Result<(), String> {
        self.begin_plan_scoped_with(None, || Ok(()))
    }

    pub fn begin_plan_scoped_with(
        &self,
        expected_revision: Option<u64>,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let mut state = self.lock();
        if let Some(error) = Self::write_scope_error(&state, expected_revision) {
            return Err(error);
        }
        if state.current.is_some() {
            return Err("动作已失效".into());
        }
        // Callers use this callback only for atomic plan-cursor checks. It
        // must never re-enter this gate.
        confirm()?;
        state.last_action = None;
        state.last_receipt = None;
        state.last_dispatched = false;
        Ok(())
    }

    // Read-only plans are allowed after a sticky UNKNOWN write because they
    // do not reserve the action slot or cross a mutation boundary. They still
    // obey stop, correction and task-completion lifecycle boundaries.
    #[cfg(test)]
    pub fn begin_readonly_plan(&self) -> Result<(), String> {
        self.begin_readonly_plan_scoped_with(None, || Ok(()))
    }

    pub fn begin_readonly_plan_scoped_with(
        &self,
        expected_revision: Option<u64>,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let state = self.lock();
        if let Some(error) = Self::lifecycle_scope_error(&state, expected_revision) {
            return Err(error);
        }
        if state.current.is_some() {
            return Err("动作已失效".into());
        }
        confirm()?;
        Ok(())
    }

    #[cfg(test)]
    pub fn try_finish(&self) -> bool {
        self.try_finish_scoped_at(self.revision())
    }

    pub fn try_finish_scoped_at(&self, expected_revision: u64) -> bool {
        let mut state = self.lock();
        if state.routing
            || state.revision != expected_revision
            || state.stopped
            || state.finished
            || state.unknown
            || state.current.is_some()
        {
            return false;
        }
        state.finished = true;
        true
    }

    pub fn check_open(&self) -> Result<(), String> {
        self.lock().write_error().map_or(Ok(()), Err)
    }

    // Lifecycle checks deliberately ignore UNKNOWN. Read-only observation is
    // still allowed after an uncertain write, while every new write is closed.
    pub fn check_lifecycle(&self) -> Result<(), String> {
        self.lock().lifecycle_error().map_or(Ok(()), Err)
    }

    pub fn check_scope(&self, expected_revision: u64) -> Result<(), String> {
        let state = self.lock();
        Self::lifecycle_scope_error(&state, Some(expected_revision)).map_or(Ok(()), Err)
    }

    pub(crate) fn accepts_verified_result(&self, expected_revision: u64) -> bool {
        let state = self.lock();
        !state.stopped && state.revision == expected_revision
    }

    pub fn check_scoped_open(&self, expected_revision: Option<u64>) -> Result<(), String> {
        let state = self.lock();
        Self::write_scope_error(&state, expected_revision).map_or(Ok(()), Err)
    }
}

mod leases;
#[cfg(test)]
mod tests;
