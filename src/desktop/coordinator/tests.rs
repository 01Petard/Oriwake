// [INPUT]: coordinator.rs的公开与内部接口。
// [OUTPUT]: 验证 CommitGate与观察快照。
// [POS]: 仅在测试构建中编译，由 desktop/coordinator.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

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
    let snapshot = ObservationSnapshot::new(gate.session_id(), gate.task_id(), gate.intent_id(), gate.revision());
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
    let snapshot = ObservationSnapshot::new(gate.session_id(), gate.task_id(), gate.intent_id(), gate.revision());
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
        let observe = || ObservationSnapshot::new(gate.session_id(), gate.task_id(), gate.intent_id(), gate.revision());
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
        let snapshot = ObservationSnapshot::new(gate.session_id(), gate.task_id(), gate.intent_id(), gate.revision());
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
            gate.acquire_scoped_observation_with(None, Some(changes.permit(snapshot, sampled_at)), || Ok(()),)
                .unwrap_err(),
            STALE_OBSERVATION,
        );

        let fresh = ObservationSnapshot::new(gate.session_id(), gate.task_id(), gate.intent_id(), gate.revision());
        gate.record_snapshot(fresh).unwrap();
        let lease = gate
            .acquire_scoped_observation_with(None, Some(changes.permit(fresh, Instant::now())), || Ok(()))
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
    assert!(gate.mark_dispatched(ActionLease::Owned(wrong_session)).is_err());
    let wrong_generation = ActionTicket {
        generation: first.generation + 1,
        ..first
    };
    assert!(gate.mark_dispatched(ActionLease::Owned(wrong_generation)).is_err());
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
