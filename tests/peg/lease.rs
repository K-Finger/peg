// Tests for `TaskRepository::claim`, `claim_next`, `renew`, `release`, `complete`, and
// `recover_expired_leases` when agents talk to the server over an unreliable network.
// Scenarios cover lost responses and retries, a partitioned agent whose lease expires and
// moves to another agent, the exact expiry second, and server clock jumps. `ManualClock`
// stands in for the server clock.

use std::cell::Cell;

use peg::error::Error;
use peg::task::model::{Priority, TaskStatus};
use peg::task::repository::{DEFAULT_READY_LIMIT, MAX_LEASE_SECS};

use crate::common::{Fx, LEASE, T0, holder, status};

#[test]
fn claim_issues_lease_measured_on_server_clock() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let task = fx.task("t");

    let claimed = fx.tasks().claim(&task.id, &agent.id, LEASE).unwrap();

    assert_eq!(claimed.status, TaskStatus::Active);
    assert_eq!(claimed.claimed_by.as_deref(), Some(agent.id.as_str()));
    assert_eq!(
        (claimed.lease_expires_at, claimed.updated_at),
        (Some(T0 + LEASE), T0)
    );
    assert!(claimed.lease_id.is_some());
}

#[test]
fn claim_rejects_non_positive_or_too_long_lease_duration() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let task = fx.task("t");

    for duration in [0, -1, MAX_LEASE_SECS + 1, i64::MAX] {
        let result = fx.tasks().claim(&task.id, &agent.id, duration);
        assert!(
            matches!(result, Err(Error::InvalidInput(_))),
            "duration {duration}: {result:?}"
        );
    }
    assert_eq!(
        fx.tasks().find_by_id(&task.id).unwrap().status,
        TaskStatus::Todo
    );
}

#[test]
fn claim_accepts_the_longest_allowed_lease() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let task = fx.task("t");

    let claimed = fx
        .tasks()
        .claim(&task.id, &agent.id, MAX_LEASE_SECS)
        .unwrap();

    assert_eq!(claimed.lease_expires_at, Some(T0 + MAX_LEASE_SECS));
}

#[test]
fn claim_of_missing_task_returns_not_found() {
    let fx = Fx::new();
    let agent = fx.agent("a");

    assert!(matches!(
        fx.tasks().claim("missing", &agent.id, LEASE),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn second_agent_cannot_claim_a_leased_task() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    let b = fx.agent("b");

    let result = fx.tasks().claim(&claimed.id, &b.id, LEASE);

    assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
}

#[test]
fn retried_claim_after_lost_response_returns_the_original_lease() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    fx.clock.advance(5);

    let retried = fx
        .tasks()
        .claim(&claimed.id, claimed.claimed_by.as_ref().unwrap(), LEASE)
        .unwrap();

    assert_eq!(
        (retried.lease_id, retried.lease_expires_at),
        (claimed.lease_id, Some(T0 + LEASE))
    );
}

#[test]
fn retried_claim_after_own_lease_expired_does_not_extend_it() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    fx.clock.advance(LEASE);

    let result = fx
        .tasks()
        .claim(&claimed.id, claimed.claimed_by.as_ref().unwrap(), LEASE);

    assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
}

#[test]
fn claim_rejects_task_whose_dependency_was_added_after_ready_listing() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let task = fx.task("t");
    let ready = fx
        .tasks()
        .list_ready(&fx.project.id, DEFAULT_READY_LIMIT)
        .unwrap();
    fx.tasks()
        .add_dependency(&task.id, &fx.task("new prerequisite").id)
        .unwrap();

    let result = fx.tasks().claim(&ready[0].id, &agent.id, LEASE);

    assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
}

#[test]
fn claim_conflict_names_why_the_task_is_not_claimable() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let milestone = fx.task_with("m", |t| t.is_milestone = true);
    let blocked = fx.task("blocked");
    fx.tasks()
        .add_dependency(&blocked.id, &milestone.id)
        .unwrap();
    let held = fx.claimed("held", "b");

    for (task, reason) in [
        (&milestone, "milestone"),
        (&blocked, "prerequisites"),
        (&held, "already claimed"),
    ] {
        let error = fx.tasks().claim(&task.id, &agent.id, LEASE).unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
}

#[test]
fn lease_is_completable_until_expiry_and_recoverable_from_expiry() {
    let fx = Fx::new();
    let early = fx.claimed("early", "a");
    let late = fx.claimed("late", "b");

    fx.clock.set(T0 + LEASE - 1);
    let completed = fx
        .tasks()
        .complete(&early.id, holder(&early), early.lease_id.as_ref().unwrap())
        .unwrap();
    fx.clock.set(T0 + LEASE);
    let rejected = fx
        .tasks()
        .complete(&late.id, holder(&late), late.lease_id.as_ref().unwrap());
    let recovered = fx.tasks().recover_expired_leases().unwrap();

    assert_eq!(
        (completed.status, completed.completed_at),
        (TaskStatus::Done, Some(T0 + LEASE - 1))
    );
    assert!(matches!(rejected, Err(Error::Conflict(_))), "{rejected:?}");
    assert_eq!(recovered, 1);
    let late = fx.tasks().find_by_id(&late.id).unwrap();
    assert_eq!(
        (
            late.status,
            late.claimed_by,
            late.lease_id,
            late.lease_expires_at
        ),
        (TaskStatus::Todo, None, None, None)
    );
}

#[test]
fn partitioned_agent_cannot_complete_after_its_lease_moves_to_another_agent() {
    let fx = Fx::new();
    let stale = fx.claimed("t", "a");
    let b = fx.agent("b");
    // Agent a loses connectivity past its lease. The server recovers the task and b claims it.
    fx.clock.advance(LEASE + 60);
    fx.tasks().recover_expired_leases().unwrap();
    let fresh = fx.tasks().claim(&stale.id, &b.id, LEASE).unwrap();

    let late_completion =
        fx.tasks()
            .complete(&stale.id, holder(&stale), stale.lease_id.as_ref().unwrap());
    let completed = fx
        .tasks()
        .complete(&fresh.id, holder(&fresh), fresh.lease_id.as_ref().unwrap())
        .unwrap();

    assert!(
        matches!(late_completion, Err(Error::Conflict(_))),
        "{late_completion:?}"
    );
    assert_ne!(fresh.lease_id, stale.lease_id);
    assert_eq!(
        (completed.status, completed.claimed_by),
        (TaskStatus::Done, Some(b.id))
    );
}

#[test]
fn retried_completion_after_lost_response_returns_the_first_result() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    let agent = holder(&claimed);
    let lease = claimed.lease_id.as_ref().unwrap();
    let first = fx.tasks().complete(&claimed.id, agent, lease).unwrap();
    fx.clock.advance(LEASE * 10);

    let retried = fx.tasks().complete(&claimed.id, agent, lease).unwrap();

    assert_eq!(
        (retried.status, retried.completed_at, retried.updated_at),
        (TaskStatus::Done, first.completed_at, first.updated_at)
    );
}

#[test]
fn completion_is_rejected_after_a_human_cancels_the_task() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    fx.tasks()
        .update(&claimed.id, status(TaskStatus::Canceled))
        .unwrap();

    let result = fx.tasks().complete(
        &claimed.id,
        holder(&claimed),
        claimed.lease_id.as_ref().unwrap(),
    );

    assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
    assert_eq!(
        fx.tasks().find_by_id(&claimed.id).unwrap().status,
        TaskStatus::Canceled
    );
}

#[test]
fn server_clock_stepping_backward_keeps_lease_alive() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    // NTP steps the server clock back past the claim time.
    fx.clock.set(T0 - 3600);

    assert_eq!(fx.tasks().recover_expired_leases().unwrap(), 0);
    assert!(
        fx.tasks()
            .complete(
                &claimed.id,
                holder(&claimed),
                claimed.lease_id.as_ref().unwrap()
            )
            .is_ok()
    );
}

#[test]
fn recovery_releases_only_expired_leases() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let short = fx
        .tasks()
        .claim(&fx.task("short").id, &agent.id, 10)
        .unwrap();
    let long = fx
        .tasks()
        .claim(&fx.task("long").id, &agent.id, 100)
        .unwrap();
    fx.clock.advance(10);

    assert_eq!(fx.tasks().recover_expired_leases().unwrap(), 1);
    assert_eq!(
        fx.tasks().find_by_id(&short.id).unwrap().status,
        TaskStatus::Todo
    );
    assert_eq!(
        fx.tasks().find_by_id(&long.id).unwrap().status,
        TaskStatus::Active
    );
}

#[test]
fn renewal_extends_a_live_lease_from_now_and_keeps_its_id() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    let agent = holder(&claimed);
    let lease = claimed.lease_id.as_deref().unwrap();
    fx.clock.advance(LEASE - 1);

    let renewed = fx.tasks().renew(&claimed.id, agent, lease, LEASE).unwrap();
    // Past the original expiry, the renewed lease still blocks recovery and completes.
    fx.clock.advance(LEASE - 1);

    assert_eq!(renewed.lease_id.as_deref(), Some(lease));
    assert_eq!(
        (renewed.lease_expires_at, renewed.updated_at),
        (Some(T0 + 2 * LEASE - 1), T0 + LEASE - 1)
    );
    assert_eq!(fx.tasks().recover_expired_leases().unwrap(), 0);
    assert_eq!(
        fx.tasks()
            .complete(&claimed.id, agent, lease)
            .unwrap()
            .status,
        TaskStatus::Done
    );
}

#[test]
fn renewal_is_rejected_for_expired_foreign_or_invalid_leases() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    let agent = holder(&claimed);
    let lease = claimed.lease_id.as_deref().unwrap();

    assert!(matches!(
        fx.tasks().renew(&claimed.id, agent, "other", LEASE),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        fx.tasks().renew("missing", agent, lease, LEASE),
        Err(Error::NotFound(_))
    ));
    for duration in [0, i64::MAX] {
        let result = fx.tasks().renew(&claimed.id, agent, lease, duration);
        assert!(
            matches!(result, Err(Error::InvalidInput(_))),
            "{duration}: {result:?}"
        );
    }
    // An expired lease cannot be revived, even before recovery reclaims it.
    fx.clock.advance(LEASE);
    assert!(matches!(
        fx.tasks().renew(&claimed.id, agent, lease, LEASE),
        Err(Error::Conflict(_))
    ));
    assert_eq!(
        fx.tasks().find_by_id(&claimed.id).unwrap().lease_expires_at,
        Some(T0 + LEASE)
    );
}

#[test]
fn release_returns_the_task_to_todo_for_any_agent_and_retries_succeed() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    let agent = holder(&claimed);
    let lease = claimed.lease_id.as_deref().unwrap();
    fx.clock.advance(1);

    let released = fx.tasks().release(&claimed.id, agent, lease).unwrap();
    let retried = fx.tasks().release(&claimed.id, agent, lease).unwrap();

    assert_eq!(
        (
            released.status,
            released.claimed_by.as_deref(),
            released.lease_id.as_deref(),
            released.lease_expires_at,
            released.updated_at
        ),
        (TaskStatus::Todo, None, None, None, T0 + 1)
    );
    assert_eq!(
        (retried.status, retried.updated_at),
        (TaskStatus::Todo, T0 + 1)
    );
    let other = fx.agent("b");
    fx.tasks().claim(&claimed.id, &other.id, LEASE).unwrap();
    // The old holder's late retry must not release the new holder's lease.
    assert!(matches!(
        fx.tasks().release(&claimed.id, agent, lease),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn release_accepts_an_expired_lease_until_recovery_but_not_a_completed_one() {
    let fx = Fx::new();
    let expired = fx.claimed("expired", "a");
    let finished = fx.claimed("finished", "b");
    let finisher = holder(&finished);
    let finished_lease = finished.lease_id.as_deref().unwrap();
    fx.tasks()
        .complete(&finished.id, finisher, finished_lease)
        .unwrap();
    fx.clock.advance(LEASE);

    let released = fx
        .tasks()
        .release(
            &expired.id,
            holder(&expired),
            expired.lease_id.as_deref().unwrap(),
        )
        .unwrap();

    assert_eq!(released.status, TaskStatus::Todo);
    assert!(matches!(
        fx.tasks().release(&finished.id, finisher, finished_lease),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        fx.tasks().release("missing", finisher, finished_lease),
        Err(Error::NotFound(_))
    ));
    assert_eq!(
        fx.tasks().find_by_id(&finished.id).unwrap().status,
        TaskStatus::Done
    );
}

#[test]
fn lease_calls_are_rejected_for_an_agent_that_does_not_hold_the_task() {
    // Another agent presents the holder's lease ID, as colliding client IDs would.
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    let lease = claimed.lease_id.as_deref().unwrap();
    let other = fx.agent("b");

    let renewed = fx.tasks().renew(&claimed.id, &other.id, lease, LEASE);
    let released = fx.tasks().release(&claimed.id, &other.id, lease);
    let completed = fx.tasks().complete(&claimed.id, &other.id, lease);

    for result in [renewed, released, completed] {
        assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
    }
    let task = fx.tasks().find_by_id(&claimed.id).unwrap();
    assert_eq!(
        (task.status, task.claimed_by, task.lease_expires_at),
        (TaskStatus::Active, claimed.claimed_by, Some(T0 + LEASE))
    );
}

#[test]
fn claim_next_takes_tasks_in_ready_order_and_returns_none_when_nothing_is_ready() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let low = fx.task_with("low", |t| t.priority = Priority::Low);
    let prereq = fx.task("prereq");
    let blocked = fx.task_with("blocked", |t| t.priority = Priority::Urgent);
    let high = fx.task_with("high", |t| t.priority = Priority::High);
    fx.tasks().add_dependency(&blocked.id, &prereq.id).unwrap();
    let calls = Cell::new(0);
    let next = || {
        calls.set(calls.get() + 1);
        fx.tasks()
            .claim_next(
                &fx.project.id,
                &agent.id,
                &format!("lease-{}", calls.get()),
                LEASE,
            )
            .unwrap()
            .map(|t| t.id)
    };

    let first_three = [next(), next(), next()];
    let while_blocked = next();
    let prereq_claim = fx.tasks().find_by_id(&prereq.id).unwrap();
    fx.tasks()
        .complete(
            &prereq.id,
            &agent.id,
            prereq_claim.lease_id.as_deref().unwrap(),
        )
        .unwrap();

    assert_eq!(
        first_three,
        [Some(high.id), Some(prereq.id.clone()), Some(low.id)]
    );
    assert_eq!(while_blocked, None);
    let unblocked = fx
        .tasks()
        .claim_next(&fx.project.id, &agent.id, "unblocked", LEASE)
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            unblocked.id,
            unblocked.claimed_by,
            unblocked.lease_expires_at
        ),
        (blocked.id, Some(agent.id), Some(T0 + LEASE))
    );
}

#[test]
fn claim_next_rejects_invalid_input_and_unknown_agent_without_claiming() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let task = fx.task("t");
    let p = &fx.project.id;

    for (label, result) in [
        ("zero duration", fx.tasks().claim_next(p, &agent.id, "l", 0)),
        (
            "blank lease",
            fx.tasks().claim_next(p, &agent.id, " ", LEASE),
        ),
        (
            "unknown agent",
            fx.tasks().claim_next(p, "ghost", "l", LEASE),
        ),
    ] {
        assert!(
            matches!(result, Err(Error::InvalidInput(_))),
            "{label}: {result:?}"
        );
    }
    assert_eq!(
        fx.tasks().find_by_id(&task.id).unwrap().status,
        TaskStatus::Todo
    );
}

#[test]
fn claim_next_rejects_an_unknown_agent_when_no_task_is_ready() {
    let fx = Fx::new();

    let result = fx.tasks().claim_next(&fx.project.id, "ghost", "l", LEASE);

    assert!(matches!(result, Err(Error::InvalidInput(_))), "{result:?}");
}

#[test]
fn retried_claim_next_returns_the_task_its_lease_already_holds() {
    // The first response was lost; the agent retries with the same lease ID.
    let fx = Fx::new();
    let agent = fx.agent("a");
    let first = fx.task_with("first", |t| t.priority = Priority::High);
    let second = fx.task("second");
    let p = &fx.project.id;
    let original = fx
        .tasks()
        .claim_next(p, &agent.id, "lease-1", LEASE)
        .unwrap()
        .unwrap();
    fx.clock.advance(1);

    let retried = fx
        .tasks()
        .claim_next(p, &agent.id, "lease-1", LEASE)
        .unwrap()
        .unwrap();

    assert_eq!(original.id, first.id);
    assert_eq!(
        (retried.id, retried.lease_id, retried.lease_expires_at),
        (first.id, Some("lease-1".into()), Some(T0 + LEASE))
    );
    assert_eq!(
        fx.tasks().find_by_id(&second.id).unwrap().status,
        TaskStatus::Todo
    );
    // Another agent presenting the same lease ID gets its own task.
    let other = fx.agent("b");
    let others = fx
        .tasks()
        .claim_next(p, &other.id, "lease-1", LEASE)
        .unwrap()
        .unwrap();
    assert_eq!(others.id, second.id);
}

#[test]
fn claim_next_with_an_expired_lease_id_claims_a_new_task() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let first = fx.task_with("first", |t| t.priority = Priority::High);
    let second = fx.task("second");
    let p = &fx.project.id;
    fx.tasks()
        .claim_next(p, &agent.id, "lease-1", LEASE)
        .unwrap();
    fx.clock.advance(LEASE);

    let reclaimed = fx
        .tasks()
        .claim_next(p, &agent.id, "lease-1", LEASE)
        .unwrap()
        .unwrap();

    assert_eq!(reclaimed.id, second.id);
    assert_eq!(
        fx.tasks().find_by_id(&first.id).unwrap().status,
        TaskStatus::Active
    );
}

#[test]
fn milestones_hold_dependent_work_until_a_human_signs_them_off() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let milestone = fx.task_with("v0.1 approved", |t| t.is_milestone = true);
    let after = fx.task("after release");
    fx.tasks().add_dependency(&after.id, &milestone.id).unwrap();
    let p = &fx.project.id;

    let ready = fx.tasks().list_ready(p, DEFAULT_READY_LIMIT).unwrap();
    let next = fx.tasks().claim_next(p, &agent.id, "l1", LEASE).unwrap();
    let direct = fx.tasks().claim(&milestone.id, &agent.id, LEASE);
    fx.tasks()
        .update(&milestone.id, status(TaskStatus::Done))
        .unwrap();

    assert!(ready.is_empty(), "{ready:?}");
    assert!(next.is_none(), "{next:?}");
    assert!(matches!(direct, Err(Error::Conflict(_))), "{direct:?}");
    let released = fx
        .tasks()
        .claim_next(p, &agent.id, "l2", LEASE)
        .unwrap()
        .unwrap();
    assert_eq!(released.id, after.id);
}

#[test]
fn canceled_milestone_keeps_blocking_until_its_dependency_is_removed() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    let milestone = fx.task_with("v0.1 approved", |t| t.is_milestone = true);
    let after = fx.task("after release");
    fx.tasks().add_dependency(&after.id, &milestone.id).unwrap();
    let p = &fx.project.id;
    fx.tasks()
        .update(&milestone.id, status(TaskStatus::Canceled))
        .unwrap();

    let ready = fx.tasks().list_ready(p, DEFAULT_READY_LIMIT).unwrap();
    let next = fx.tasks().claim_next(p, &agent.id, "l1", LEASE).unwrap();
    let direct = fx.tasks().claim(&after.id, &agent.id, LEASE);
    fx.tasks()
        .remove_dependency(&after.id, &milestone.id)
        .unwrap();

    assert!(ready.is_empty(), "{ready:?}");
    assert!(next.is_none(), "{next:?}");
    assert!(matches!(direct, Err(Error::Conflict(_))), "{direct:?}");
    let released = fx
        .tasks()
        .claim_next(p, &agent.id, "l2", LEASE)
        .unwrap()
        .unwrap();
    assert_eq!(released.id, after.id);
}
