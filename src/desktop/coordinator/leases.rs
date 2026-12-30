// [INPUT]: CommitGate和动作票据。
// [OUTPUT]: 约束动作预留、分流期间的派发和终态回执。
// [POS]: 由 desktop/coordinator.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl CommitGate {
    // Reserve the only write slot. Reads do not touch this slot, so read-only
    // observation can keep making progress while a write awaits evidence.
    // Acquiring an action and advancing the caller's plan cursor must be one
    // linearized event. The callback runs while the gate lock is held and is
    // rolled back by the caller when it fails.
    #[cfg(test)]
    pub fn acquire_with(&self, confirm: impl FnOnce() -> Result<(), String>) -> Result<ActionLease, String> {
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
        if state.routing && state.identity_matches(ticket) && !state.stopped {
            return Err("正在确认用户意图，未提交动作".into());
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
                receipt.ticket == ticket && receipt.outcome == ActionOutcome::Failed && !state.last_dispatched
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

    pub fn abort_with(&self, lease: ActionLease, confirm: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let ActionLease::Owned(ticket) = lease else {
            return Ok(());
        };
        let mut state = self.lock();
        let Some(active) = state.current else {
            let terminal = state.last_receipt.is_some_and(|receipt| receipt.ticket == ticket);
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

    #[cfg(test)]
    pub fn outcome(&self) -> ActionOutcome {
        self.lock()
            .last_receipt
            .map_or(ActionOutcome::Unsubmitted, |receipt| receipt.outcome)
    }

    #[cfg(test)]
    pub fn current_action(&self) -> Option<ActionId> {
        self.lock().current.map(|active| active.ticket.action)
    }

    #[cfg(test)]
    pub fn current_ticket(&self) -> Option<ActionTicket> {
        self.lock().current.map(|active| active.ticket)
    }

    #[cfg(test)]
    pub fn last_receipt(&self) -> Option<ActionReceipt> {
        self.lock().last_receipt
    }

    pub fn terminal_receipt(&self, ticket: ActionTicket) -> Option<ActionReceipt> {
        self.lock()
            .last_receipt
            .filter(|receipt| receipt.ticket == ticket && receipt.outcome.is_terminal())
    }
}
