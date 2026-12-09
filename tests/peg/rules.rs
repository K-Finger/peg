// Tests for the rule tables in `task::rules`: each test breaks one rule through the
// repository write that checks it and confirms the write is refused with `Conflict`.

use peg::error::Error;
use peg::task::model::{TaskStatus, UpdateTask};

use crate::common::{Fx, LEASE, status};

fn is_conflict<T: std::fmt::Debug>(result: &Result<T, Error>) -> bool {
    matches!(result, Err(Error::Conflict(_)))
}

#[test]
fn unflagging_a_milestone_does_not_skip_its_sign_off() {
    let fx = Fx::new();
    let prerequisite = fx.task("prerequisite");
    let milestone = fx.task_with("milestone", |t| t.is_milestone = true);
    fx.tasks()
        .add_dependency(&milestone.id, &prerequisite.id)
        .unwrap();

    let signed_off = fx.tasks().update(
        &milestone.id,
        UpdateTask {
            is_milestone: Some(false),
            status: Some(TaskStatus::Done),
            ..Default::default()
        },
    );

    assert!(is_conflict(&signed_off), "{signed_off:?}");
}

#[test]
fn a_canceled_milestone_keeps_its_flag_so_dependents_keep_waiting() {
    let fx = Fx::new();
    let milestone = fx.task_with("milestone", |t| t.is_milestone = true);
    let dependent = fx.task("dependent");
    fx.tasks()
        .add_dependency(&dependent.id, &milestone.id)
        .unwrap();
    fx.tasks()
        .update(&milestone.id, status(TaskStatus::Canceled))
        .unwrap();

    let unflagged = fx.tasks().update(
        &milestone.id,
        UpdateTask {
            is_milestone: Some(false),
            ..Default::default()
        },
    );

    assert!(is_conflict(&unflagged), "{unflagged:?}");
    assert!(
        fx.tasks()
            .list_ready(&fx.project.id, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_plain_task_cannot_be_marked_done_past_unfinished_prerequisites() {
    let fx = Fx::new();
    let prerequisite = fx.task("prerequisite");
    let task = fx.task("task");
    fx.tasks()
        .add_dependency(&task.id, &prerequisite.id)
        .unwrap();

    let done = fx.tasks().update(&task.id, status(TaskStatus::Done));

    assert!(is_conflict(&done), "{done:?}");
}

#[test]
fn reopening_a_task_is_refused_while_a_dependent_is_in_progress() {
    let fx = Fx::new();
    let prerequisite = fx.task("prerequisite");
    let dependent = fx.task("dependent");
    fx.tasks()
        .add_dependency(&dependent.id, &prerequisite.id)
        .unwrap();
    fx.tasks()
        .update(&prerequisite.id, status(TaskStatus::Done))
        .unwrap();
    let agent = fx.agent("a");
    fx.tasks().claim(&dependent.id, &agent.id, LEASE).unwrap();

    let reopened = fx
        .tasks()
        .update(&prerequisite.id, status(TaskStatus::Ready));

    assert!(is_conflict(&reopened), "{reopened:?}");
}

#[test]
fn leaving_active_for_a_parked_status_unassigns_the_agent() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");

    let parked = fx
        .tasks()
        .update(&claimed.id, status(TaskStatus::Blocked))
        .unwrap();

    assert_eq!(
        (parked.claimed_by, parked.lease_id, parked.lease_expires_at),
        (None, None, None)
    );
}

#[test]
fn a_started_task_cannot_take_on_an_unfinished_prerequisite() {
    let fx = Fx::new();
    let claimed = fx.claimed("started", "a");
    let prerequisite = fx.task("prerequisite");

    let edge = fx.tasks().add_dependency(&claimed.id, &prerequisite.id);

    assert!(is_conflict(&edge), "{edge:?}");
}

#[test]
fn nothing_can_depend_on_a_canceled_milestone() {
    let fx = Fx::new();
    let milestone = fx.task_with("milestone", |t| t.is_milestone = true);
    fx.tasks()
        .update(&milestone.id, status(TaskStatus::Canceled))
        .unwrap();
    let task = fx.task("task");

    let edge = fx.tasks().add_dependency(&task.id, &milestone.id);

    assert!(is_conflict(&edge), "{edge:?}");
}

#[test]
fn claiming_a_done_task_reports_it_is_not_ready() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    let done = fx.tasks().complete(claimed.lease().unwrap()).unwrap();
    let other = fx.agent("b");

    let claim = fx.tasks().claim(&done.id, &other.id, LEASE);

    let Err(Error::Conflict(reason)) = claim else {
        panic!("{claim:?}");
    };
    assert!(reason.reason.contains("is not ready"), "{reason}");
}
