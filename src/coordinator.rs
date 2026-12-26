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

    pub fn permit(
        self: &Arc<Self>,
        snapshot: ObservationSnapshot,
        sampled_at: Instant,
    ) -> ObservationPermit {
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
        (current.0 != self.generation)
            .then_some(current.1)
            .flatten()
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

    pub fn owned(self) -> Option<ActionTicket> {
        match self {
            Self::Owned(ticket) => Some(ticket),
            Self::Borrowed(_) => None,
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
    pub fn is_unknown(self) -> bool {
        self == Self::Unknown
    }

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
        self.lifecycle_error().or_else(|| {
            self.unknown
                .then(|| "上次操作结果待核对，已停止".to_owned())
        })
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
}

impl Default for CommitGate {
    fn default() -> Self {
        Self::identified(SessionId::next(), TaskId::next(), IntentId::next())
    }
}

impl CommitGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn identified(session: SessionId, task: TaskId, intent: IntentId) -> Self {
        Self {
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

    pub fn ticket(&self, snapshot: Option<ObservationSnapshot>) -> ActionTicket {
        let state = self.lock();
        ActionTicket::new(
            state.session,
            state.task,
            state.intent,
            state.generation,
            snapshot,
        )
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
        Ok(state
            .snapshot
            .is_some_and(|current| current.id == snapshot.id))
    }

    pub fn stop(&self) {
        let mut state = self.lock();
        state.stopped = true;
        state.normalize_unresolved_dispatch();
    }

    pub fn is_stopped(&self) -> bool {
        self.lock().stopped
    }

    pub fn is_unknown(&self) -> bool {
        self.lock().unknown
    }

    pub fn is_in_flight(&self) -> bool {
        self.lock().current.is_some()
    }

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

    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    pub fn is_finished(&self) -> bool {
        self.lock().finished
    }

    // Correction and completion share one linearization word. Exactly one can
    // win, even when they arrive on different threads at the same instant.
    pub fn revise(&self) -> bool {
        let mut state = self.lock();
        if state.stopped || state.finished {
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
        Self::lifecycle_scope_error(state, expected_revision).or_else(|| {
            state
                .unknown
                .then(|| "上次操作结果待核对，已停止".to_owned())
        })
    }

    // Starting a fresh tool plan retires the previous action's dispatch
    // report. It is only legal after that action has reached a terminal
    // receipt and no uncertain native boundary remains.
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

    pub fn try_finish(&self) -> bool {
        self.try_finish_scoped_at(self.revision())
    }

    pub fn try_finish_scoped_at(&self, expected_revision: u64) -> bool {
        let mut state = self.lock();
        if state.revision != expected_revision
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

    // Reserve the only write slot. Reads do not touch this slot, so read-only
    // observation can keep making progress while a write awaits evidence.
    // Acquiring an action and advancing the caller's plan cursor must be one
    // linearized event. The callback runs while the gate lock is held and is
    // rolled back by the caller when it fails.
    pub fn acquire_with(
        &self,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<ActionLease, String> {
        self.acquire_scoped_with(None, confirm)
    }

    pub fn acquire_scoped_with(
        &self,
        expected_revision: Option<u64>,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<ActionLease, String> {
        self.acquire_scoped_observation_with(expected_revision, None, confirm)
    }

    pub(crate) fn acquire_scoped_observation_with(
        &self,
        expected_revision: Option<u64>,
        observation: Option<ObservationPermit>,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<ActionLease, String> {
        let mut state = self.lock();
        if let Some(error) = Self::write_scope_error(&state, expected_revision) {
            return Err(error);
        }
        if let Some(active) = state.current {
            if observation.is_some() || !state.identity_matches(active.ticket) {
                return Err("动作已失效".into());
            }
            confirm()?;
            return Ok(ActionLease::Borrowed(active.ticket));
        }
        if let Some(permit) = observation.as_ref() {
            permit.check(state.snapshot)?;
        }
        confirm()?;
        let ticket = ActionTicket::new(
            state.session,
            state.task,
            state.intent,
            state.generation,
            state.snapshot,
        );
        state.pending.insert(ticket.action, ticket);
        state.current = Some(ActiveAction {
            ticket,
            dispatched: false,
        });
        state.observation_permit = observation;
        Ok(ActionLease::Owned(ticket))
    }

    // Nested plans run inside an outer owned action (for example one agent
    // tool delegating to a task plan). They may reset and advance their own
    // plan cursor, but cannot replace or retire the outer ticket.
    pub fn begin_shared_plan_scoped_with(
        &self,
        expected_revision: Option<u64>,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let state = self.lock();
        if let Some(error) = Self::write_scope_error(&state, expected_revision) {
            return Err(error);
        }
        let Some(active) = state.current else {
            return Err("动作尚未提交明确回执".into());
        };
        if !state.identity_matches(active.ticket) {
            return Err("动作已失效".into());
        }
        confirm()
    }

    // A read-only plan may be nested inside an already owned write action (a
    // tool that observes between two edits) and may also run after a sticky
    // UNKNOWN. It never takes, replaces or closes the outer action slot.
    pub fn begin_shared_readonly_plan_scoped_with(
        &self,
        expected_revision: Option<u64>,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let state = self.lock();
        if let Some(error) = Self::lifecycle_scope_error(&state, expected_revision) {
            return Err(error);
        }
        confirm()
    }

    pub fn mark_dispatched(&self, lease: ActionLease) -> Result<(), String> {
        let ticket = lease.ticket();
        let mut state = self.lock();
        if state.pending.get(&ticket.action).copied() != Some(ticket) {
            return Err("动作已失效".into());
        }
        let was_current = state
            .current
            .is_some_and(|active| active.ticket.action == ticket.action);
        if state
            .current
            .is_some_and(|active| active.ticket == ticket && !active.dispatched)
            && let Some(permit) = state.observation_permit.as_ref()
        {
            permit.check(state.snapshot)?;
        }
        // Crossing the native boundary is irreversible evidence. Never lose it
        // merely because cancellation or an intent update raced the write.
        let lifecycle_changed = state.stopped || state.finished || !state.identity_matches(ticket);
        let already_unknown = state.unknown;
        if was_current {
            if let Some(active) = state.current.as_mut() {
                active.dispatched = true;
            }
            state.dispatch_seq = state.dispatch_seq.saturating_add(1);
        }
        state.last_dispatched = true;
        // One committed write invalidates the observation it was based on as
        // well as every older snapshot. The current ticket already carries a
        // copy, so delayed verification for this action still has its baseline.
        state.snapshot = None;
        if lifecycle_changed || already_unknown {
            state.unknown = true;
            if was_current {
                state.current = None;
                state.observation_permit = None;
            }
            state.pending.remove(&ticket.action);
            let receipt = ActionReceipt::unknown(ticket);
            state.last_action = Some(receipt.ticket.action);
            state.last_receipt = Some(receipt);
            return Err(state
                .lifecycle_error()
                .unwrap_or_else(|| "上次操作结果待核对，已停止".into()));
        }
        if !was_current {
            return Err("动作已失效".into());
        }
        Ok(())
    }

    // Delayed native work (navigation checks, observations and verification)
    // must prove that the exact ticket which authorized it is still the one
    // and only current action. Lifecycle changes are surfaced as their real
    // stop/correction errors; a stale or mismatched ticket simply isn't
    // current.
    pub fn lease_is_current(&self, lease: ActionLease) -> Result<bool, String> {
        let ticket = lease.ticket();
        let state = self.lock();
        if let Some(error) = state.lifecycle_error() {
            return Err(error);
        }
        Ok(state.identity_matches(ticket)
            && state.pending.get(&ticket.action).copied() == Some(ticket)
            && state.current.is_some_and(|active| active.ticket == ticket))
    }

    // Terminal receipts are accepted once for the current action, and only
    // from the caller that created the lease. A borrowed caller may report
    // that the shared action crossed a native boundary, but it can never
    // finish, release, or mark the owner's action UNKNOWN.
    pub fn complete_with(
        &self,
        lease: ActionLease,
        outcome: ActionOutcome,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        self.complete_with_observation(lease, outcome, None, confirm)
    }

    pub(crate) fn complete_with_observation(
        &self,
        lease: ActionLease,
        outcome: ActionOutcome,
        verified: Option<ObservationSnapshot>,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let ActionLease::Owned(ticket) = lease else {
            return Err("共享动作只能由发起者提交回执".into());
        };
        let mut state = self.lock();
        if !outcome.is_terminal() {
            return Err("动作已失效".into());
        }
        let Some(active) = state.current else {
            return Err("动作已失效".into());
        };
        if !state.identity_matches(ticket)
            || active.ticket.action != ticket.action
            || active.ticket.generation != ticket.generation
        {
            return Err("动作已失效".into());
        }
        let outcome = if state.unknown
            || outcome == ActionOutcome::Unknown
            || (active.dispatched && outcome == ActionOutcome::Failed)
        {
            ActionOutcome::Unknown
        } else {
            outcome
        };
        // Validate the caller's plan-cursor transition before changing the
        // ticket, so a failed CAS never leaves a terminal receipt with a
        // stuck IN_FLIGHT plan step.
        confirm()?;
        // A tool may explicitly hand off an observation verified after the
        // last dispatch. Never preserve its original authorization snapshot
        // or an observation from a failed or uncertain action.
        state.snapshot = verified.filter(|snapshot| {
            active.dispatched
                && outcome == ActionOutcome::Succeeded
                && Some(*snapshot) != ticket.snapshot
                && state.snapshot == Some(*snapshot)
                && state.snapshot_identity_matches(*snapshot)
        });
        state.pending.remove(&active.ticket.action);
        state.current = None;
        state.observation_permit = None;
        state.last_action = Some(active.ticket.action);
        state.last_dispatched = active.dispatched;
        if outcome == ActionOutcome::Unknown {
            state.unknown = true;
        }
        state.last_receipt = Some(ActionReceipt {
            ticket: active.ticket,
            outcome,
        });
        Ok(())
    }

    pub fn complete(&self, lease: ActionLease, outcome: ActionOutcome) -> Result<(), String> {
        self.complete_with(lease, outcome, || Ok(()))
    }

    pub fn release_unsubmitted_with(
        &self,
        lease: ActionLease,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let ActionLease::Owned(ticket) = lease else {
            return Err("共享动作只能由发起者释放".into());
        };
        let mut state = self.lock();
        let Some(active) = state.current else {
            // stop/revise may retire an unsubmitted action while its owner is
            // still unwinding. That already produced the one allowed Failed
            // receipt; releasing it again is an idempotent acknowledgement,
            // never a second terminal transition.
            let same_unsubmitted_failure = state.last_receipt.is_some_and(|receipt| {
                receipt.ticket == ticket
                    && receipt.outcome == ActionOutcome::Failed
                    && !state.last_dispatched
            });
            if !same_unsubmitted_failure || state.unknown {
                return Err("动作已失效".into());
            }
            confirm()?;
            return Ok(());
        };
        if active.ticket != ticket || active.dispatched || state.unknown {
            return Err("动作已失效".into());
        }
        confirm()?;
        state.snapshot = None;
        state.pending.remove(&active.ticket.action);
        state.current = None;
        state.observation_permit = None;
        state.last_action = Some(ticket.action);
        state.last_dispatched = false;
        state.last_receipt = Some(ActionReceipt::terminal(ticket, false));
        Ok(())
    }

    pub fn release_unsubmitted(&self, lease: ActionLease) -> Result<(), String> {
        self.release_unsubmitted_with(lease, || Ok(()))
    }

    // A borrowed plan advances or rolls back its own cursor while the outer
    // owner keeps the ticket alive. This never completes, releases or aborts
    // the shared action.
    pub fn confirm_shared_with(
        &self,
        lease: ActionLease,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let ActionLease::Borrowed(ticket) = lease else {
            return Err("发起者必须使用完成或中止接口提交票据".into());
        };
        let state = self.lock();
        let borrowed_current = state
            .current
            .is_some_and(|active| active.ticket == ticket && state.identity_matches(ticket));
        let terminal_shared = state
            .last_receipt
            .is_some_and(|receipt| receipt.ticket == ticket && receipt.outcome.is_terminal());
        if !borrowed_current && !terminal_shared {
            return Err("动作尚未提交明确回执".into());
        }
        confirm()
    }

    pub fn confirm_scoped_with(
        &self,
        expected_revision: Option<u64>,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let state = self.lock();
        if let Some(error) = Self::lifecycle_scope_error(&state, expected_revision) {
            return Err(error);
        }
        confirm()
    }

    pub fn confirm_lifecycle_with(
        &self,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let state = self.lock();
        state.lifecycle_error().map_or_else(|| confirm(), Err)
    }

    pub fn abort_with(
        &self,
        lease: ActionLease,
        confirm: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let ActionLease::Owned(ticket) = lease else {
            return Ok(());
        };
        let mut state = self.lock();
        let Some(active) = state.current else {
            let terminal = state
                .last_receipt
                .is_some_and(|receipt| receipt.ticket == ticket);
            if !terminal {
                return Err("动作已失效".into());
            }
            confirm()?;
            return Ok(());
        };
        if active.ticket != ticket {
            return Err("动作已失效".into());
        }
        confirm()?;
        state.snapshot = None;
        let outcome = if active.dispatched || state.unknown {
            state.unknown = true;
            ActionOutcome::Unknown
        } else {
            ActionOutcome::Failed
        };
        state.pending.remove(&active.ticket.action);
        state.current = None;
        state.observation_permit = None;
        state.last_action = Some(active.ticket.action);
        state.last_dispatched = active.dispatched;
        state.last_receipt = Some(ActionReceipt {
            ticket: active.ticket,
            outcome,
        });
        Ok(())
    }

    pub fn abort(&self, lease: ActionLease) -> Result<(), String> {
        self.abort_with(lease, || Ok(()))
    }

    pub fn outcome(&self) -> ActionOutcome {
        self.lock()
            .last_receipt
            .map_or(ActionOutcome::Unsubmitted, |receipt| receipt.outcome)
    }

    pub fn current_action(&self) -> Option<ActionId> {
        self.lock().current.map(|active| active.ticket.action)
    }

    pub fn last_action(&self) -> Option<ActionId> {
        self.lock().last_action
    }

    pub fn current_ticket(&self) -> Option<ActionTicket> {
        self.lock().current.map(|active| active.ticket)
    }

    pub fn last_receipt(&self) -> Option<ActionReceipt> {
        self.lock().last_receipt
    }

    pub fn terminal_receipt(&self, ticket: ActionTicket) -> Option<ActionReceipt> {
        self.lock()
            .last_receipt
            .filter(|receipt| receipt.ticket == ticket && receipt.outcome.is_terminal())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::thread;

    fn acquire(gate: &CommitGate) -> ActionLease {
        gate.acquire_with(|| Ok(())).unwrap()
    }

    #[test]
    fn identities_are_nonzero_and_monotonic() {
        let values = [
            SessionId::next().get(),
            TaskId::next().get(),
            IntentId::next().get(),
            SnapshotId::next().get(),
            ActionId::next().get(),
        ];
        assert!(values.into_iter().all(|value| value != 0));
        let first = ActionId::next().get();
        let second = ActionId::next().get();
        assert!(second > first);
    }

    #[test]
    fn one_action_has_one_dispatch_and_one_terminal_receipt() {
        let gate = CommitGate::default();
        let lease = acquire(&gate);
        gate.mark_dispatched(lease).unwrap();
        gate.complete(lease, ActionOutcome::Succeeded).unwrap();
        assert_eq!(gate.outcome(), ActionOutcome::Succeeded);
        assert!(gate.complete(lease, ActionOutcome::Succeeded).is_err());
        let next = acquire(&gate);
        assert!(next.is_owned());
        assert!(!gate.was_dispatched());
    }

    #[test]
    fn snapshots_bind_full_identity_and_revision_to_tickets() {
        let gate = CommitGate::default();
        let snapshot = ObservationSnapshot::new(
            gate.session_id(),
            gate.task_id(),
            gate.intent_id(),
            gate.revision(),
        );
        gate.record_snapshot(snapshot).unwrap();
        assert!(gate.snapshot_is_current(snapshot).unwrap());
        let lease = acquire(&gate);
        assert_eq!(lease.ticket().snapshot, Some(snapshot));

        let wrong_revision = ObservationSnapshot {
            revision: snapshot.revision + 1,
            ..snapshot
        };
        assert!(gate.record_snapshot(wrong_revision).is_err());
        assert!(gate.revise());
        assert!(gate.current_snapshot().is_none());
        assert!(gate.snapshot_is_current(snapshot).is_err());
    }

    #[test]
    fn dispatch_consumes_the_snapshot_but_the_action_keeps_its_baseline() {
        let gate = CommitGate::default();
        let snapshot = ObservationSnapshot::new(
            gate.session_id(),
            gate.task_id(),
            gate.intent_id(),
            gate.revision(),
        );
        gate.record_snapshot(snapshot).unwrap();
        let lease = acquire(&gate);
        assert_eq!(lease.ticket().snapshot, Some(snapshot));

        gate.mark_dispatched(lease).unwrap();
        assert!(!gate.snapshot_is_current(snapshot).unwrap());
        assert!(gate.current_snapshot().is_none());
        assert_eq!(lease.ticket().snapshot, Some(snapshot));

        // A nested caller shares the still-open action and therefore its
        // original baseline; it cannot obtain a fresh snapshot while the
        // action remains in flight.
        let borrowed = gate.acquire_with(|| Ok(())).unwrap();
        assert_eq!(borrowed, ActionLease::Borrowed(lease.ticket()));
        gate.complete(lease, ActionOutcome::Succeeded).unwrap();
        assert!(!gate.snapshot_is_current(snapshot).unwrap());
        let next = gate.acquire_with(|| Ok(())).unwrap();
        assert_eq!(next.ticket().snapshot, None);
    }

    #[test]
    fn only_successful_dispatch_can_handoff_the_verified_observation() {
        for (dispatched, outcome, keeps_verified) in [
            (true, ActionOutcome::Succeeded, true),
            (false, ActionOutcome::Succeeded, false),
            (true, ActionOutcome::Unknown, false),
        ] {
            let gate = CommitGate::default();
            let observe = || {
                ObservationSnapshot::new(
                    gate.session_id(),
                    gate.task_id(),
                    gate.intent_id(),
                    gate.revision(),
                )
            };
            let before = observe();
            gate.record_snapshot(before).unwrap();
            let lease = acquire(&gate);
            if dispatched {
                gate.mark_dispatched(lease).unwrap();
            }
            let verified = observe();
            gate.record_snapshot(verified).unwrap();
            gate.complete_with_observation(lease, outcome, Some(verified), || Ok(()))
                .unwrap();
            assert!(!gate.snapshot_is_current(before).unwrap());
            assert_eq!(gate.snapshot_is_current(verified).unwrap(), keeps_verified);
        }
    }

    #[test]
    fn replayed_desktop_changes_close_old_observation_before_reservation_and_dispatch() {
        for reason in ["focus_changed", "window_changed", "application_changed"] {
            let gate = CommitGate::default();
            let snapshot = ObservationSnapshot::new(
                gate.session_id(),
                gate.task_id(),
                gate.intent_id(),
                gate.revision(),
            );
            gate.record_snapshot(snapshot).unwrap();
            let changes = Arc::<ObservationChanges>::default();
            let sampled_at = Instant::now();
            let permit = changes.permit(snapshot, sampled_at);
            let lease = gate
                .acquire_scoped_observation_with(None, Some(permit.clone()), || Ok(()))
                .unwrap();
            let checkpoint = gate.dispatch_checkpoint();

            // Replay leaving the target and returning to it. The same AX
            // identity at the end does not reset the observation generation.
            changes.invalidate(reason);
            changes.invalidate(reason);
            assert_eq!(gate.mark_dispatched(lease).unwrap_err(), STALE_OBSERVATION);
            assert!(!gate.dispatched_since(checkpoint));
            gate.release_unsubmitted(lease).unwrap();
            gate.record_snapshot(snapshot).unwrap();
            assert_eq!(
                gate.acquire_scoped_observation_with(
                    None,
                    Some(changes.permit(snapshot, sampled_at)),
                    || Ok(()),
                )
                .unwrap_err(),
                STALE_OBSERVATION,
            );

            let fresh = ObservationSnapshot::new(
                gate.session_id(),
                gate.task_id(),
                gate.intent_id(),
                gate.revision(),
            );
            gate.record_snapshot(fresh).unwrap();
            let lease = gate
                .acquire_scoped_observation_with(
                    None,
                    Some(changes.permit(fresh, Instant::now())),
                    || Ok(()),
                )
                .unwrap();
            gate.mark_dispatched(lease).unwrap();
            changes.invalidate(reason);
            gate.complete(lease, ActionOutcome::Succeeded).unwrap();
            assert_eq!(gate.dispatch_checkpoint(), checkpoint + 1);
        }
    }

    #[test]
    fn unknown_is_sticky_but_read_only_calls_stay_open() {
        let gate = CommitGate::default();
        let lease = acquire(&gate);
        gate.mark_dispatched(lease).unwrap();
        gate.complete(lease, ActionOutcome::Unknown).unwrap();
        assert!(gate.is_unknown());
        assert_eq!(gate.check_open().unwrap_err(), "上次操作结果待核对，已停止");
        assert!(gate.check_lifecycle().is_ok());
        gate.begin_readonly_plan().unwrap();
        assert!(gate.begin_plan().is_err());
        assert!(gate.acquire_with(|| Ok(())).is_err());
    }

    #[test]
    fn late_and_out_of_order_receipts_cannot_change_current_action() {
        let gate = CommitGate::default();
        let first = acquire(&gate);
        gate.mark_dispatched(first).unwrap();
        gate.complete(first, ActionOutcome::Succeeded).unwrap();
        assert!(gate.complete(first, ActionOutcome::Failed).is_err());
        let second = acquire(&gate);
        assert!(gate.complete(first, ActionOutcome::Failed).is_err());
        assert_eq!(gate.current_action(), Some(second.ticket().action));
        assert_eq!(gate.outcome(), ActionOutcome::Succeeded);
    }

    #[test]
    fn shared_lease_borrows_without_owning_or_closing_the_ticket() {
        let gate = CommitGate::default();
        let owner = acquire(&gate);
        let borrowed = gate.acquire_with(|| Ok(())).unwrap();
        assert_eq!(borrowed, ActionLease::Borrowed(owner.ticket()));
        gate.mark_dispatched(borrowed).unwrap();
        assert!(gate.complete(borrowed, ActionOutcome::Succeeded).is_err());
        assert!(gate.abort(borrowed).is_ok());
        assert_eq!(gate.current_action(), Some(owner.ticket().action));
        gate.confirm_shared_with(borrowed, || Ok(())).unwrap();
        gate.complete(owner, ActionOutcome::Succeeded).unwrap();
        assert!(gate.complete(borrowed, ActionOutcome::Succeeded).is_err());
    }

    #[test]
    fn stop_revise_commit_and_finish_have_one_winner() {
        let gate = CommitGate::default();
        assert!(gate.try_finish());
        assert!(!gate.revise());

        let gate = CommitGate::default();
        let old_revision = gate.revision();
        assert!(gate.revise());
        assert!(!gate.try_finish_scoped_at(old_revision));
        assert!(gate.try_finish());

        let gate = CommitGate::default();
        gate.stop();
        assert!(!gate.try_finish());
        assert!(gate.acquire_with(|| Ok(())).is_err());
    }

    #[test]
    fn concurrent_finish_and_revise_have_exactly_one_winner() {
        for _ in 0..64 {
            let gate = CommitGate::default();
            let expected = gate.revision();
            let barrier = Arc::new(Barrier::new(2));
            let a = gate.clone();
            let b = gate.clone();
            let ba = barrier.clone();
            let bb = barrier.clone();
            let finish = thread::spawn(move || {
                ba.wait();
                a.try_finish_scoped_at(expected)
            });
            let revise = thread::spawn(move || {
                bb.wait();
                b.revise()
            });
            assert_ne!(finish.join().unwrap(), revise.join().unwrap());
        }
    }

    #[test]
    fn unsubmitted_failure_releases_the_slot_for_a_new_attempt() {
        let gate = CommitGate::default();
        let first = acquire(&gate);
        gate.release_unsubmitted(first).unwrap();
        assert_eq!(gate.outcome(), ActionOutcome::Failed);
        assert!(!gate.is_unknown());
        assert!(!gate.was_dispatched());
        let second = acquire(&gate);
        gate.mark_dispatched(second).unwrap();
        gate.complete(second, ActionOutcome::Succeeded).unwrap();
        assert_eq!(gate.outcome(), ActionOutcome::Succeeded);
    }

    #[test]
    fn dispatched_failure_is_sticky_unknown_and_cannot_be_replayed() {
        let gate = CommitGate::default();
        let first = acquire(&gate);
        gate.mark_dispatched(first).unwrap();
        gate.complete(first, ActionOutcome::Failed).unwrap();
        assert!(gate.is_unknown());
        assert_eq!(gate.outcome(), ActionOutcome::Unknown);
        assert!(gate.acquire_with(|| Ok(())).is_err());
        assert!(gate.check_lifecycle().is_ok());
    }

    #[test]
    fn revision_or_identity_mismatch_is_rejected() {
        let gate = CommitGate::default();
        let first = acquire(&gate).ticket();
        let wrong_session = ActionTicket {
            session: SessionId::next(),
            ..first
        };
        assert!(
            gate.mark_dispatched(ActionLease::Owned(wrong_session))
                .is_err()
        );
        let wrong_generation = ActionTicket {
            generation: first.generation + 1,
            ..first
        };
        assert!(
            gate.mark_dispatched(ActionLease::Owned(wrong_generation))
                .is_err()
        );
        gate.mark_dispatched(ActionLease::Owned(first)).unwrap();
        let wrong_intent = ActionTicket {
            intent: IntentId::next(),
            ..first
        };
        assert!(
            gate.complete(ActionLease::Owned(wrong_intent), ActionOutcome::Succeeded)
                .is_err()
        );
        gate.complete(ActionLease::Owned(first), ActionOutcome::Succeeded)
            .unwrap();
    }

    #[test]
    fn dispatch_racing_revise_preserves_the_dispatched_fact() {
        let gate = CommitGate::default();
        let first = acquire(&gate);
        gate.mark_dispatched(first).unwrap();
        assert!(gate.revise());
        assert!(gate.is_unknown());
        assert!(gate.was_dispatched());
        assert_eq!(gate.outcome(), ActionOutcome::Unknown);
        assert!(gate.current_action().is_none());
        assert!(gate.complete(first, ActionOutcome::Succeeded).is_err());
    }

    #[test]
    fn unsubmitted_stop_or_revise_retires_current_without_unknown() {
        let gate = CommitGate::default();
        let first = acquire(&gate);
        gate.stop();
        assert!(!gate.is_unknown());
        assert!(!gate.was_dispatched());
        assert!(gate.current_action().is_none());
        assert_eq!(gate.outcome(), ActionOutcome::Failed);
        assert!(gate.release_unsubmitted(first).is_ok());

        let gate = CommitGate::default();
        let first = acquire(&gate);
        assert!(gate.revise());
        assert!(!gate.is_unknown());
        assert!(gate.current_action().is_none());
        assert_eq!(gate.outcome(), ActionOutcome::Failed);
        assert!(gate.mark_dispatched(first).is_err());

        let second = acquire(&gate);
        gate.mark_dispatched(second).unwrap();
        gate.complete(second, ActionOutcome::Succeeded).unwrap();
        assert_eq!(gate.outcome(), ActionOutcome::Succeeded);
    }

    #[test]
    fn unsubmitted_release_is_idempotent_only_for_the_same_failed_receipt() {
        let gate = CommitGate::default();
        let first = acquire(&gate);
        gate.stop();
        gate.release_unsubmitted(first).unwrap();
        // It may be acknowledged repeatedly while unwinding, but the receipt
        // and sticky lifecycle state are never rewritten.
        gate.release_unsubmitted(first).unwrap();
        assert_eq!(gate.last_receipt().unwrap().outcome, ActionOutcome::Failed);
        assert!(!gate.is_unknown());

        let gate = CommitGate::default();
        let first = acquire(&gate);
        gate.mark_dispatched(first).unwrap();
        gate.stop();
        assert_eq!(gate.outcome(), ActionOutcome::Unknown);
        assert!(gate.release_unsubmitted(first).is_err());
        assert_eq!(gate.outcome(), ActionOutcome::Unknown);
    }

    #[test]
    fn unsubmitted_stop_followed_by_late_dispatch_is_rejected() {
        let gate = CommitGate::default();
        let first = acquire(&gate);
        gate.stop();
        assert!(gate.mark_dispatched(first).is_err());
        assert!(!gate.is_unknown());
        assert!(!gate.was_dispatched());
        assert!(gate.current_action().is_none());
    }

    #[test]
    fn stop_racing_dispatch_never_leaves_a_reserved_action() {
        for _ in 0..64 {
            let gate = CommitGate::default();
            let first = acquire(&gate);
            let barrier = Arc::new(Barrier::new(2));
            let dispatch_gate = gate.clone();
            let stop_gate = gate.clone();
            let dispatch_barrier = barrier.clone();
            let stop_barrier = barrier.clone();
            let dispatch = thread::spawn(move || {
                dispatch_barrier.wait();
                dispatch_gate.mark_dispatched(first)
            });
            let stop = thread::spawn(move || {
                stop_barrier.wait();
                stop_gate.stop();
            });
            let dispatched = dispatch.join().unwrap().is_ok();
            stop.join().unwrap();
            assert!(gate.current_action().is_none());
            assert_eq!(gate.is_unknown(), dispatched);
            assert!(!gate.try_finish());
            assert!(gate.acquire_with(|| Ok(())).is_err());
        }
    }

    #[test]
    fn readonly_plan_cannot_bypass_stop_or_current_action() {
        let gate = CommitGate::default();
        let _first = acquire(&gate);
        assert!(gate.begin_readonly_plan().is_err());
        gate.stop();
        assert_eq!(gate.begin_readonly_plan().unwrap_err(), "已取消");
    }
}
