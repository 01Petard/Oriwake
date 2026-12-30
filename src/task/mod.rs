// [INPUT]: CommitGate与任务标识。
// [OUTPUT]: 为执行器提供意图修订、分流等待与动作租约。
// [POS]: 连接计划校验、执行器和桌面实现。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// A plan carries labels and intent only. Native handles never leave the AX worker.
#[cfg(test)]
use crate::desktop::coordinator::{ActionId, ActionTicket};
use crate::desktop::coordinator::{ActionLease, ActionOutcome, CommitGate, IntentId, SessionId, TaskId};
use serde::Deserialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

mod execution;
mod plan;
pub use execution::*;
pub use plan::*;
const CLOSED: usize = 1 << 9;
const IN_FLIGHT: usize = 1 << 8;
#[derive(Default)]
struct CancelState {
    // Plan position only. Lifecycle, intent generation, reservations and
    // terminal receipts all live in the single linearized CommitGate.
    state: AtomicUsize,
    gate: CommitGate,
    local_closed: AtomicBool,
    scope: Option<(CommitGate, u64, bool)>,
}
#[derive(Default, Clone)]
pub struct Cancel(Arc<CancelState>);
impl Cancel {
    pub fn identified(session: SessionId, task: TaskId, intent: IntentId) -> Self {
        Self(Arc::new(CancelState {
            gate: CommitGate::identified(session, task, intent),
            ..CancelState::default()
        }))
    }
    pub fn session_id(&self) -> SessionId {
        self.gate().session_id()
    }
    pub fn task_id(&self) -> TaskId {
        self.gate().task_id()
    }
    pub fn intent_id(&self) -> IntentId {
        self.gate().intent_id()
    }
    pub fn revision(&self) -> u64 {
        self.gate().revision()
    }
    pub fn record_snapshot(&self, snapshot: crate::desktop::coordinator::ObservationSnapshot) -> Result<(), String> {
        self.gate().record_snapshot(snapshot)
    }
    pub fn snapshot_is_current(
        &self,
        snapshot: crate::desktop::coordinator::ObservationSnapshot,
    ) -> Result<bool, String> {
        self.gate().snapshot_is_current(snapshot)
    }
    #[cfg(test)]
    pub fn action_ticket(&self) -> Option<ActionTicket> {
        self.gate().current_ticket()
    }
    #[cfg(test)]
    pub fn outcome(&self) -> ActionOutcome {
        self.gate().outcome()
    }
    #[cfg(test)]
    pub fn was_dispatched(&self) -> bool {
        self.gate().was_dispatched()
    }
    pub fn is_unknown(&self) -> bool {
        self.gate().is_unknown()
    }
    pub fn stop(&self) {
        self.0.local_closed.store(true, Ordering::Release);
        if self.0.scope.is_none() {
            self.0.gate.stop();
        }
    }
    // A task stays alive across corrections. Each planning round and its
    // tools share one snapshot; an older snapshot can never become current.
    pub fn publish_revision(&self, inbox: &Sender<String>, text: String) -> bool {
        self.gate().publish_revision(|| inbox.send(text).is_ok())
    }
    pub fn set_routing(&self, held: bool) {
        self.gate().set_routing(held);
    }
    pub fn wait_for_route(&self) {
        self.gate().wait_for_route();
    }
    pub fn revise(&self) -> bool {
        self.gate().revise()
    }
    pub fn scoped(&self) -> Self {
        let (gate, expected) = self.0.scope.as_ref().map_or_else(
            || (self.gate().clone(), self.gate().revision()),
            |(gate, expected, _)| (gate.clone(), *expected),
        );
        Self(Arc::new(CancelState {
            state: AtomicUsize::default(),
            gate,
            local_closed: AtomicBool::default(),
            scope: Some((self.gate().clone(), expected, false)),
        }))
    }

    // A detached worker observes the root lifecycle and intent generation but
    // is cancelled independently when its own handle is stopped. This is what
    // OCR, prefetch and model workers need: stopping a stale worker must never
    // cancel the user's foreground task.
    pub fn worker_scope(&self) -> Self {
        let (gate, expected) = self.0.scope.as_ref().map_or_else(
            || (self.gate().clone(), self.gate().revision()),
            |(gate, expected, _)| (gate.clone(), *expected),
        );
        Self(Arc::new(CancelState {
            state: AtomicUsize::default(),
            gate,
            local_closed: AtomicBool::default(),
            scope: Some((self.gate().clone(), expected, true)),
        }))
    }
    fn gate(&self) -> &CommitGate {
        self.0.scope.as_ref().map_or(&self.0.gate, |(gate, _, _)| gate)
    }
    fn scope_revision(&self) -> Option<u64> {
        self.0.scope.as_ref().map(|(_, revision, _)| *revision)
    }
    fn local_cancelled(&self) -> bool {
        self.0.local_closed.load(Ordering::Acquire) || self.0.state.load(Ordering::Acquire) & CLOSED != 0
    }
    fn ensure_local_open(&self) -> Result<(), String> {
        (!self.local_cancelled()).then_some(()).ok_or_else(|| "已取消".into())
    }
    pub fn mark_dispatched(&self, lease: ActionLease) -> Result<(), String> {
        self.gate().mark_dispatched(lease)
    }
    pub fn lease_is_current(&self, lease: ActionLease) -> Result<bool, String> {
        self.gate().lease_is_current(lease)
    }
    pub fn dispatch_checkpoint(&self) -> u64 {
        self.gate().dispatch_checkpoint()
    }
    pub fn dispatched_since(&self, checkpoint: u64) -> bool {
        self.gate().dispatched_since(checkpoint)
    }
    pub fn current_dispatched(&self) -> bool {
        self.gate().current_dispatched()
    }
    pub fn superseded(&self) -> bool {
        self.0
            .scope
            .as_ref()
            .is_some_and(|(gate, epoch, _)| gate.revision() != *epoch)
    }
    // Linearize completing an agent request with publishing a correction.
    // A correction arriving after this claim is routed as a new turn by UI.
    pub fn try_finish(&self) -> bool {
        let Some((gate, epoch, detached)) = self.0.scope.as_ref() else {
            return false;
        };
        if *detached || self.local_cancelled() {
            return false;
        }
        gate.try_finish_scoped_at(*epoch)
    }
    pub fn check(&self) -> Result<(), String> {
        self.ensure_local_open()?;
        if let Some((gate, epoch, _)) = &self.0.scope {
            gate.check_scope(*epoch)
        } else {
            self.gate().check_lifecycle()
        }
    }
    // A worker can finish the intent before the main thread drains its
    // verified result. Completion closes execution, but the result still
    // belongs to the same intent.
    pub(crate) fn accepts_verified_result(&self) -> bool {
        !self.local_cancelled()
            && self
                .scope_revision()
                .is_some_and(|revision| self.gate().accepts_verified_result(revision))
    }
    pub(crate) fn is_stopped(&self) -> bool {
        self.gate().is_stopped()
    }
    // Read-only observation stays open after UNKNOWN. Starting any new write
    // must use this stricter check and is rejected until a fresh task/session.
    pub fn check_write(&self) -> Result<(), String> {
        self.ensure_local_open()?;
        if let Some((gate, epoch, _)) = &self.0.scope {
            gate.check_scoped_open(Some(*epoch))
        } else {
            self.gate().check_open()
        }
    }
    fn reset_plan_cursor(&self, in_flight_error: &str) -> Result<(), String> {
        self.ensure_local_open()?;
        self.0
            .state
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                (value & (CLOSED | IN_FLIGHT) == 0).then_some(0)
            })
            .map(|_| ())
            .map_err(|value| {
                if value & CLOSED != 0 {
                    "已取消".to_owned()
                } else {
                    in_flight_error.to_owned()
                }
            })
    }
    // Sequential agent tools each run a new zero-based plan. Never clear a
    // concurrent stop or reuse a reservation with an uncertain outcome.
    pub fn begin_tool_plan(&self) -> Result<(), String> {
        self.gate().begin_plan_scoped_with(self.scope_revision(), || {
            self.reset_plan_cursor("上次操作结果待核对，已停止")
        })
    }
    pub fn begin_readonly_plan(&self) -> Result<(), String> {
        self.gate()
            .begin_readonly_plan_scoped_with(self.scope_revision(), || self.reset_plan_cursor("动作已失效"))
    }
    pub fn begin_shared_plan(&self) -> Result<(), String> {
        self.gate()
            .begin_shared_plan_scoped_with(self.scope_revision(), || self.reset_plan_cursor("动作已失效"))
    }
    pub fn begin_shared_readonly_plan(&self) -> Result<(), String> {
        self.gate()
            .begin_shared_readonly_plan_scoped_with(self.scope_revision(), || self.reset_plan_cursor("动作已失效"))
    }
    pub fn begin_action(&self) -> Result<ActionLease, String> {
        self.gate()
            .acquire_scoped_with(self.scope_revision(), || self.ensure_local_open())
    }
    pub(crate) fn begin_observed_action(
        &self,
        permit: crate::desktop::coordinator::ObservationPermit,
    ) -> Result<ActionLease, String> {
        self.gate()
            .acquire_scoped_observation_with(self.scope_revision(), Some(permit), || self.ensure_local_open())
    }
    fn change(&self, from: usize, to: usize) -> Result<Option<ActionLease>, String> {
        let transition = || {
            self.ensure_local_open()?;
            self.0
                .state
                .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire)
                .map(|_| ())
                .map_err(|_| "动作已失效".to_owned())
        };
        if from & IN_FLIGHT == 0 && to & IN_FLIGHT != 0 {
            let lease = self.gate().acquire_scoped_with(self.scope_revision(), transition)?;
            return Ok(Some(lease));
        }
        self.gate().confirm_scoped_with(self.scope_revision(), transition)?;
        Ok(None)
    }
    pub fn interrupt(&self, plan: &Plan) -> Result<Option<Plan>, String> {
        self.stop();
        let prior = self.0.state.fetch_or(CLOSED, Ordering::AcqRel);
        if plan.pilot() || plan.last().op == Op::Shortcut {
            return Err("已让出控制，已提交的操作不会重放。请说明下一步".into());
        }
        if prior & IN_FLIGHT != 0 {
            return Err("操作结果待核对，已停止，不会重放".into());
        }
        if self.gate().is_unknown() {
            return Err("操作结果待核对，已停止，不会重放".into());
        }
        if prior & CLOSED != 0 {
            return Err("该任务已结束".into());
        }
        Ok((prior < plan.0.len()).then(|| Plan(plan.0[prior..].to_vec())))
    }

    #[cfg(test)]
    pub fn action_id(&self) -> Option<ActionId> {
        self.action_ticket().map(|ticket| ticket.action)
    }
    pub fn finish_action(&self, lease: ActionLease, outcome: ActionOutcome) -> Result<(), String> {
        self.gate().complete(lease, outcome)
    }
    pub fn release_action(&self, lease: ActionLease) -> Result<(), String> {
        self.gate().release_unsubmitted(lease)
    }
    // Close an action that failed after its reservation. An unsubmitted
    // failure releases the slot so a deterministic retry is possible; a
    // failure after the native boundary becomes sticky UNKNOWN and is never
    // replayed.
    pub fn abort_lease(&self, lease: ActionLease) -> Result<(), String> {
        self.gate().abort(lease)
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Bounds(pub f64, pub f64, pub f64, pub f64);
pub enum Notice {
    Usage(crate::services::model::Usage),
    Progress(String),
    Located(Bounds, String),
    Confirm(Bounds, String, Sender<()>, Instant),
    Verified(String),
}

// Waiting must distinguish a proven absence from an incomplete observation.
// A sparse AX response, a focused-app mismatch, or an observation that has
// not settled cannot prove that a control does not exist.
pub enum WaitProbe<T> {
    Found(T, Bounds),
    AbsentSettled,
    AbsentProvisional,
}

pub trait Desktop {
    type Target;
    fn switch(&mut self, _name: &str, _launch: bool, _cancel: &Cancel, _lease: ActionLease) -> Result<(), String> {
        Err("练习中不能切换应用".into())
    }
    fn baidu(&mut self, _browser: &str, _query: &str, _cancel: &Cancel, _lease: ActionLease) -> Result<(), String> {
        Err("练习中不能打开网页".into())
    }
    fn resource(&mut self, _step: &Step, _cancel: &Cancel, _lease: ActionLease) -> Result<String, String> {
        Err("练习中不能打开文件或网页".into())
    }
    fn mark(&mut self, _label: &str, _cancel: &Cancel) -> Result<Bounds, String> {
        Err("练习中不能标注屏幕".into())
    }
    fn scroll(&mut self, _lines: i32, _cancel: &Cancel, _lease: ActionLease) -> Result<(), String> {
        Err("练习中不能滚动窗口".into())
    }
    fn find(&mut self, step: &Step, cancel: &Cancel) -> Result<Option<(Self::Target, Bounds)>, String>;
    fn wait_probe(&mut self, step: &Step, cancel: &Cancel) -> Result<WaitProbe<Self::Target>, String> {
        match self.find(step, cancel)? {
            Some((target, bounds)) => Ok(WaitProbe::Found(target, bounds)),
            None if self.absence_settled(step, cancel)? => Ok(WaitProbe::AbsentSettled),
            None => Ok(WaitProbe::AbsentProvisional),
        }
    }
    // Some target types can prove that a complete, settled observation no
    // longer contains the requested control. The default stays conservative
    // so mocks and lifecycle-only targets keep the ordinary wait behavior.
    fn absence_settled(&mut self, _step: &Step, _cancel: &Cancel) -> Result<bool, String> {
        Ok(false)
    }
    fn checked(&self, target: &Self::Target) -> Option<bool>;
    fn press(&mut self, step: &Step, target: Self::Target, cancel: &Cancel, lease: ActionLease) -> Result<(), String>;
    fn fill(
        &mut self,
        _step: &Step,
        _text: &str,
        _target: Self::Target,
        _cancel: &Cancel,
        _lease: ActionLease,
    ) -> Result<(), String> {
        Err("当前环境不支持填写字段".into())
    }
}
pub const CONFIRM: Duration = Duration::from_secs(15);
pub(crate) fn await_permission(rx: Receiver<()>, deadline: Instant, cancel: &Cancel) -> Result<(), String> {
    loop {
        cancel.check()?;
        if Instant::now() >= deadline {
            return Err("确认已过期，操作已取消".into());
        }
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(()) if Instant::now() < deadline => return cancel.check(),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => return Err("已取消本次操作".into()),
        }
    }
}
#[cfg(test)]
mod tests;
