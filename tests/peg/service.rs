//! These tests check how `TaskService` and `AgentService` combine repository operations and
//! handle transaction failures.

use peg::error::Error;
use peg::task::model::UpdateTask;
use peg::task::model::{BoardStatus, TaskStatus};
use rusqlite::TransactionState;

use crate::common::{Fx, ids, new_task, status};

#[test]
fn create_adds_an_edge_to_each_prerequisite() {
    let fx = Fx::new();
    let (a, b) = (fx.task("a"), fx.task("b"));

    let task = fx
        .task_service()
        .create(new_task(&fx.project.id, "c"), &[&a.id, &b.id])
        .unwrap();

    let prerequisites = fx.tasks().list_dependencies(&task.id).unwrap();
    assert_eq!(ids(&prerequisites), [a.id.as_str(), b.id.as_str()]);
}

#[test]
fn create_with_a_missing_prerequisite_leaves_no_task_and_no_gap() {
    let fx = Fx::new();
    let a = fx.task("a");

    let err = fx
        .task_service()
        .create(new_task(&fx.project.id, "b"), &[&a.id, "missing"])
        .unwrap_err();

    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    assert_eq!(
        ids(&fx.tasks().list_by_project(&fx.project.id).unwrap()),
        [a.id.as_str()]
    );
    assert_eq!(fx.task("next").sequence_number, 2);
}

#[test]
fn create_retried_with_the_same_id_returns_the_task_and_its_edges() {
    let fx = Fx::new();
    let a = fx.task("a");
    let first = fx
        .task_service()
        .create(new_task(&fx.project.id, "b"), &[&a.id])
        .unwrap();

    let mut again = new_task(&fx.project.id, "b");
    again.id = Some(first.id.clone());
    let second = fx.task_service().create(again, &[&a.id]).unwrap();

    assert_eq!(second.id, first.id);
    assert_eq!(fx.tasks().list_dependencies(&first.id).unwrap().len(), 1);
}

#[test]
fn create_in_stores_the_task_with_the_given_status() {
    let fx = Fx::new();
    for wanted in [TaskStatus::Ready, TaskStatus::Blocked, TaskStatus::Done] {
        let task = fx
            .task_service()
            .create_in(new_task(&fx.project.id, "t"), wanted)
            .unwrap();
        assert_eq!(fx.tasks().find_by_id(&task.id).unwrap().status, wanted);
    }
}

#[test]
fn create_in_active_leaves_no_task_and_no_gap() {
    let fx = Fx::new();

    let err = fx
        .task_service()
        .create_in(new_task(&fx.project.id, "t"), TaskStatus::Active)
        .unwrap_err();

    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    assert!(
        fx.tasks()
            .list_by_project(&fx.project.id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(fx.task("next").sequence_number, 1);
}

#[test]
fn context_loads_edges_and_board_status() {
    let fx = Fx::new();
    let a = fx.task("a");
    let b = fx
        .task_service()
        .create(new_task(&fx.project.id, "b"), &[&a.id])
        .unwrap();
    let service = fx.task_service();

    let waiting = service.context(b.clone()).unwrap();
    assert_eq!(waiting.status, BoardStatus::Blocked);
    assert_eq!(ids(&waiting.prerequisites), [a.id.as_str()]);
    assert!(waiting.dependents.is_empty());

    let blocking = service.context(a.clone()).unwrap();
    assert_eq!(blocking.status, BoardStatus::Ready);
    assert_eq!(ids(&blocking.dependents), [b.id.as_str()]);

    fx.tasks().update(&a.id, status(TaskStatus::Done)).unwrap();
    assert_eq!(
        service.board_statuses(std::slice::from_ref(&b)).unwrap(),
        [BoardStatus::Ready]
    );
    let contexts = service.project_contexts(&fx.project.id).unwrap();
    let statuses: Vec<_> = contexts
        .iter()
        .map(|c| (c.task.title.as_str(), c.status))
        .collect();
    assert!(
        statuses.contains(&("b", BoardStatus::Ready)),
        "{statuses:?}"
    );
}

#[test]
fn find_or_register_registers_once() {
    let fx = Fx::new();
    let agents = fx.agent_service();

    let first = agents.find_or_register("claude", "devbox").unwrap();
    let second = agents.find_or_register("claude", "other").unwrap();

    assert_eq!(second.id, first.id);
    assert_eq!(second.machine, "devbox");
    assert_eq!(fx.agents().list().unwrap().len(), 1);
}

#[test]
fn writes_inside_a_caller_transaction_join_it() {
    let fx = Fx::new();

    fx.conn.execute_batch("BEGIN").unwrap();
    let task = fx.tasks().create(new_task(&fx.project.id, "t")).unwrap();
    fx.conn.execute_batch("ROLLBACK").unwrap();

    assert!(matches!(
        fx.tasks().find_by_id(&task.id),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn a_failed_nested_write_keeps_the_caller_transaction_usable() {
    let fx = Fx::new();

    fx.conn.execute_batch("BEGIN").unwrap();
    let kept = fx.task("kept");
    let failed = fx
        .task_service()
        .create(new_task(&fx.project.id, "undone"), &["missing"]);
    fx.conn.execute_batch("COMMIT").unwrap();

    assert!(matches!(failed, Err(Error::InvalidInput(_))), "{failed:?}");
    let titles: Vec<_> = fx
        .tasks()
        .list_by_project(&fx.project.id)
        .unwrap()
        .into_iter()
        .map(|t| t.title)
        .collect();
    assert_eq!(titles, ["kept"]);
    assert_eq!(kept.sequence_number, 1);
    assert_eq!(fx.task("next").sequence_number, 2);
}

#[test]
fn a_nested_write_takes_the_write_lock_before_its_checks() {
    let fx = Fx::new();
    let state = || fx.conn.transaction_state(None::<&str>).unwrap();

    fx.conn.execute_batch("BEGIN").unwrap();
    fx.tasks().list_by_project(&fx.project.id).unwrap();
    assert_eq!(state(), TransactionState::Read);
    // The write is refused, but its checks already ran under the write lock.
    let refused = fx.tasks().update("missing", UpdateTask::default());
    let held = state();
    fx.conn.execute_batch("COMMIT").unwrap();

    assert!(matches!(refused, Err(Error::NotFound(_))), "{refused:?}");
    assert_eq!(held, TransactionState::Write);
}

#[test]
fn finish_by_the_holder_completes_its_lease() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");

    let done = fx
        .task_service()
        .finish(&claimed.id, claimed.claimed_by.as_deref())
        .unwrap();

    assert_eq!(done.status, TaskStatus::Done);
    assert_eq!(
        done.lease_id, claimed.lease_id,
        "the completing lease is kept"
    );
}

#[test]
fn finish_by_anyone_but_the_holder_is_refused() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    let other = fx.agent("b");

    for actor in [None, Some(other.id.as_str())] {
        let result = fx.task_service().finish(&claimed.id, actor);

        let held_by_holder = matches!(
            &result,
            Err(Error::HeldBy { agent_id, .. }) if Some(agent_id) == claimed.claimed_by.as_ref()
        );
        assert!(held_by_holder, "{actor:?}: {result:?}");
    }
    assert_eq!(
        fx.tasks().find_by_id(&claimed.id).unwrap().status,
        TaskStatus::Active
    );
}

#[test]
fn finish_closes_an_unclaimed_task_for_a_human() {
    let fx = Fx::new();
    let task = fx.task("t");

    let done = fx.task_service().finish(&task.id, None).unwrap();

    assert_eq!(done.status, TaskStatus::Done);
}
