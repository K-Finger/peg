//! These tests verify which events task writes produce, who receives credit, and whether a failed
//! transaction rolls back its history.

use peg::error::Error;
use peg::task::model::{Actor, EventType, Priority, Task, TaskEvent, TaskStatus, UpdateTask};
use peg::task::repository::TaskRepository;
use serde_json::json;

use crate::common::{Fx, LEASE, T0, lease_of, new_task, status, temp_db};

/// Returns every event of `task`, oldest first.
fn events(fx: &Fx, task: &Task) -> Vec<TaskEvent> {
    fx.tasks().history(&task.id, u32::MAX).unwrap()
}

/// Returns the types of every event of `task`, oldest first.
fn types(fx: &Fx, task: &Task) -> Vec<EventType> {
    events(fx, task).iter().map(|e| e.event_type).collect()
}

fn as_user(fx: &Fx) -> TaskRepository<'_> {
    fx.tasks_as_user()
}

/// Counts all committed events, including events for deleted tasks.
fn count_events(fx: &Fx) -> i64 {
    fx.conn
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn create_records_the_actor_task_time_and_initial_fields() {
    let fx = Fx::new();
    let task = as_user(&fx)
        .create(CreateTaskExt::urgent_milestone(&fx, "ship it"))
        .unwrap();

    let [created] = events(&fx, &task).try_into().unwrap();
    assert_eq!(created.event_type, EventType::TaskCreated);
    assert_eq!(created.actor, "kieran");
    assert_eq!(created.agent_id, None);
    assert_eq!(created.task_id.as_deref(), Some(task.id.as_str()));
    assert_eq!(created.project_id, fx.project.id);
    assert_eq!(created.created_at, T0);
    assert_eq!(
        created.detail,
        Some(json!({ "title": "ship it", "priority": 0, "is_milestone": true }))
    );
}

/// `CreateTaskExt` supplies milestone inputs for history assertions.
struct CreateTaskExt;

impl CreateTaskExt {
    fn urgent_milestone(fx: &Fx, title: &str) -> peg::task::model::CreateTask {
        peg::task::model::CreateTask {
            priority: Priority::Urgent,
            is_milestone: true,
            ..new_task(&fx.project.id, title)
        }
    }
}

#[test]
fn repeated_create_with_client_id_records_one_event() {
    let fx = Fx::new();
    let input = || peg::task::model::CreateTask {
        id: Some("019c0000-0000-7000-8000-000000000001".into()),
        ..new_task(&fx.project.id, "t")
    };
    let task = fx.tasks().create(input()).unwrap();
    fx.tasks().create(input()).unwrap();

    assert_eq!(types(&fx, &task), [EventType::TaskCreated]);
}

#[test]
fn update_records_field_edits_priority_and_status_as_separate_events() {
    let fx = Fx::new();
    let task = fx.task("old");
    fx.clock.advance(5);

    as_user(&fx)
        .update(
            &task.id,
            UpdateTask {
                title: Some("new".into()),
                description: Some(Some("why".into())),
                priority: Some(Priority::Urgent),
                status: Some(TaskStatus::Blocked),
                ..Default::default()
            },
        )
        .unwrap();

    let events = events(&fx, &task);
    let [_, edited, priority, status] = events.as_slice() else {
        panic!("expected four events, got {events:#?}");
    };
    assert_eq!(edited.event_type, EventType::TaskUpdated);
    assert_eq!(
        edited.detail,
        Some(json!({
            "title": { "from": "old", "to": "new" },
            "description": { "from": null, "to": "why" },
        }))
    );
    assert_eq!(priority.event_type, EventType::PriorityChanged);
    assert_eq!(priority.detail, Some(json!({ "from": 2, "to": 0 })));
    assert_eq!(status.event_type, EventType::StatusChanged);
    assert_eq!(
        status.detail,
        Some(json!({ "from": "ready", "to": "blocked" }))
    );
    for event in [edited, priority, status] {
        assert_eq!(event.actor, "kieran");
        assert_eq!(event.created_at, T0 + 5);
    }
}

#[test]
fn update_that_changes_nothing_records_nothing() {
    let fx = Fx::new();
    let task = fx.task("t");

    fx.tasks().update(&task.id, UpdateTask::default()).unwrap();
    let same = UpdateTask {
        title: Some("t".into()),
        priority: Some(Priority::Medium),
        status: Some(TaskStatus::Ready),
        ..Default::default()
    };
    fx.tasks().update(&task.id, same).unwrap();

    assert_eq!(types(&fx, &task), [EventType::TaskCreated]);
}

#[test]
fn setting_a_task_done_records_completion_and_reopening_records_a_status_change() {
    let fx = Fx::new();
    let task = fx.task("t");

    as_user(&fx)
        .update(&task.id, status(TaskStatus::Done))
        .unwrap();
    as_user(&fx)
        .update(&task.id, status(TaskStatus::Ready))
        .unwrap();

    let events = events(&fx, &task);
    assert_eq!(events[1].event_type, EventType::TaskCompleted);
    assert_eq!(events[1].detail, Some(json!({ "from": "ready" })));
    assert_eq!(events[2].event_type, EventType::StatusChanged);
    assert_eq!(
        events[2].detail,
        Some(json!({ "from": "done", "to": "ready" }))
    );
}

#[test]
fn claim_and_complete_credit_the_lease_holder_once_despite_retries() {
    let fx = Fx::new();
    let agent = fx.agent("claude");
    let task = fx.task("t");
    // The repository's own actor does not apply to lease changes.
    let tasks = as_user(&fx);

    let claimed = tasks.claim(&task.id, &agent.id, LEASE).unwrap();
    tasks.claim(&task.id, &agent.id, LEASE).unwrap();
    tasks.complete(lease_of(&claimed)).unwrap();
    tasks.complete(lease_of(&claimed)).unwrap();

    let events = events(&fx, &task);
    let [_, claim, done] = events.as_slice() else {
        panic!("expected three events, got {events:#?}");
    };
    let lease_id = claimed.lease_id.as_deref().unwrap();
    assert_eq!(claim.event_type, EventType::TaskClaimed);
    assert_eq!(
        claim.detail,
        Some(json!({ "lease_id": lease_id, "expires_at": T0 + LEASE }))
    );
    assert_eq!(done.event_type, EventType::TaskCompleted);
    assert_eq!(done.detail, Some(json!({ "lease_id": lease_id })));
    for event in [claim, done] {
        assert_eq!(event.actor, "claude");
        assert_eq!(event.agent_id.as_deref(), Some(agent.id.as_str()));
    }
}

#[test]
fn claim_next_records_the_claim_once_per_lease_id() {
    let fx = Fx::new();
    let agent = fx.agent("claude");
    let task = fx.task("t");

    fx.tasks()
        .claim_next(&fx.project.id, &agent.id, "lease-1", LEASE)
        .unwrap();
    fx.tasks()
        .claim_next(&fx.project.id, &agent.id, "lease-1", LEASE)
        .unwrap();

    assert_eq!(
        types(&fx, &task),
        [EventType::TaskCreated, EventType::TaskClaimed]
    );
}

#[test]
fn rejected_lease_operations_record_nothing() {
    let fx = Fx::new();
    let (a, b) = (fx.agent("a"), fx.agent("b"));
    let task = fx.task("t");
    let claimed = fx.tasks().claim(&task.id, &a.id, LEASE).unwrap();

    fx.tasks().claim(&task.id, &b.id, LEASE).unwrap_err();
    let mut stolen = lease_of(&claimed);
    stolen.agent_id = &b.id;
    fx.tasks().complete(stolen).unwrap_err();
    fx.tasks().release(stolen).unwrap_err();
    fx.tasks().renew(lease_of(&claimed), LEASE).unwrap();

    assert_eq!(
        types(&fx, &task),
        [EventType::TaskCreated, EventType::TaskClaimed]
    );
}

#[test]
fn release_records_once_and_a_repeat_release_records_nothing() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "claude");

    fx.tasks().release(lease_of(&claimed)).unwrap();
    fx.tasks().release(lease_of(&claimed)).unwrap();

    let events = events(&fx, &claimed);
    assert_eq!(events.len(), 3);
    assert_eq!(events[2].event_type, EventType::TaskReleased);
    assert_eq!(events[2].actor, "claude");
}

#[test]
fn recovery_records_each_expired_lease_as_system_naming_the_agent() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "claude");
    let live = fx.task("live");
    let agent = claimed.claimed_by.clone().unwrap();
    fx.tasks().claim(&live.id, &agent, LEASE * 2).unwrap();
    fx.clock.advance(LEASE);

    assert_eq!(fx.tasks().recover_expired_leases().unwrap(), 1);
    assert_eq!(fx.tasks().recover_expired_leases().unwrap(), 0);

    let events = events(&fx, &claimed);
    assert_eq!(events.len(), 3);
    let expired = &events[2];
    assert_eq!(expired.event_type, EventType::LeaseExpired);
    assert_eq!(expired.actor, "system");
    assert_eq!(expired.agent_id, None);
    assert_eq!(expired.created_at, T0 + LEASE);
    assert_eq!(
        expired.detail,
        Some(json!({
            "agent_id": agent,
            "lease_id": claimed.lease_id,
            "expires_at": T0 + LEASE,
        }))
    );
    assert_eq!(
        types(&fx, &live),
        [EventType::TaskCreated, EventType::TaskClaimed]
    );
}

#[test]
fn dependency_changes_record_on_the_waiting_task_only_when_the_edge_changes() {
    let fx = Fx::new();
    let (waiter, prerequisite) = (fx.task("waiter"), fx.task("prerequisite"));
    let tasks = as_user(&fx);

    tasks.add_dependency(&waiter.id, &prerequisite.id).unwrap();
    tasks.add_dependency(&waiter.id, &prerequisite.id).unwrap();
    assert!(
        tasks
            .remove_dependency(&waiter.id, &prerequisite.id)
            .unwrap()
    );
    assert!(
        !tasks
            .remove_dependency(&waiter.id, &prerequisite.id)
            .unwrap()
    );
    tasks.add_dependency(&prerequisite.id, &waiter.id).unwrap();
    tasks
        .add_dependency(&waiter.id, &prerequisite.id)
        .unwrap_err();

    let events = events(&fx, &waiter);
    assert_eq!(
        events.iter().map(|e| e.event_type).collect::<Vec<_>>(),
        [
            EventType::TaskCreated,
            EventType::DependencyAdded,
            EventType::DependencyRemoved
        ]
    );
    for event in &events[1..] {
        assert_eq!(event.actor, "kieran");
        assert_eq!(event.detail, Some(json!({ "depends_on": prerequisite.id })));
    }
}

#[test]
fn delete_records_task_deleted_and_keeps_earlier_events_in_the_project_log() {
    let fx = Fx::new();
    let task = fx.task("doomed");
    as_user(&fx).delete(&task.id).unwrap();

    let rows: Vec<(Option<String>, String, String)> = fx
        .conn
        .prepare("SELECT task_id, event_type, detail FROM events ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].0, None,
        "events of a deleted task lose their task_id"
    );
    assert_eq!(rows[1].0, None);
    assert_eq!(rows[1].1, "task_deleted");
    let detail: serde_json::Value = serde_json::from_str(&rows[1].2).unwrap();
    assert_eq!(
        detail,
        json!({ "task_id": task.id, "sequence_number": 1, "title": "doomed" })
    );
}

#[test]
fn history_returns_the_latest_events_oldest_first() {
    let fx = Fx::new();
    let task = fx.task("t");
    for priority in [Priority::High, Priority::Urgent, Priority::Low] {
        let update = UpdateTask {
            priority: Some(priority),
            ..Default::default()
        };
        fx.tasks().update(&task.id, update).unwrap();
    }

    let latest = fx.tasks().history(&task.id, 2).unwrap();
    let details: Vec<_> = latest.iter().map(|e| e.detail.clone().unwrap()).collect();
    assert_eq!(
        details,
        [json!({ "from": 1, "to": 0 }), json!({ "from": 0, "to": 3 })]
    );
    assert!(latest[0].id < latest[1].id);
    assert_eq!(fx.tasks().history(&task.id, 100).unwrap().len(), 4);
    assert!(matches!(
        fx.tasks().history("missing", 10),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn history_excludes_other_tasks_events() {
    let fx = Fx::new();
    let (a, b) = (fx.task("a"), fx.task("b"));
    fx.tasks()
        .update(&b.id, status(TaskStatus::Blocked))
        .unwrap();

    assert_eq!(types(&fx, &a), [EventType::TaskCreated]);
}

#[test]
fn events_persist_across_reopening_the_database() {
    let (_dir, path) = temp_db();
    let task = {
        let fx = Fx::with_conn(peg::db::open(&path).unwrap());
        let task = fx.task("t");
        as_user(&fx)
            .update(&task.id, status(TaskStatus::Done))
            .unwrap();
        task
    };

    let conn = peg::db::open(&path).unwrap();
    let history = TaskRepository::new(&conn, &Actor::System)
        .history(&task.id, 10)
        .unwrap();
    let summary: Vec<_> = history
        .iter()
        .map(|e| (e.event_type, e.actor.as_str()))
        .collect();
    assert_eq!(
        summary,
        [
            (EventType::TaskCreated, "system"),
            (EventType::TaskCompleted, "kieran")
        ]
    );
}

#[test]
fn an_agents_events_keep_its_name_after_the_agent_is_deleted() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "claude");
    fx.tasks().complete(lease_of(&claimed)).unwrap();

    let agent = claimed.claimed_by.as_deref().unwrap();
    assert!(fx.agents().delete(agent).unwrap());

    let events = events(&fx, &claimed);
    assert_eq!(events[1].actor, "claude");
    assert_eq!(events[1].agent_id, None);
}

/// Renames `events` away so every event insert fails, as a full disk or a corrupt page
/// would fail it partway through a write.
fn break_event_log(fx: &Fx) {
    fx.conn
        .execute_batch("ALTER TABLE events RENAME TO moved_events")
        .unwrap();
}

/// Restores the events table after a test deliberately makes history writes fail.
fn restore_event_log(fx: &Fx) {
    fx.conn
        .execute_batch("ALTER TABLE moved_events RENAME TO events")
        .unwrap();
}

/// Asserts `result` failed with a database error, the failure `break_event_log` causes.
fn assert_failed<T: std::fmt::Debug>(label: &str, result: peg::error::Result<T>) {
    assert!(
        matches!(result, Err(Error::Database(_))),
        "{label}: {result:?}"
    );
}

#[test]
fn a_failed_event_insert_rolls_back_task_writes() {
    let fx = Fx::new();
    let agent = fx.agent("claude");
    let ready = fx.task("ready");
    let prerequisite = fx.task("prerequisite");
    let waiting = fx.task("waiting");
    fx.tasks()
        .add_dependency(&waiting.id, &prerequisite.id)
        .unwrap();
    let renewed = fx.claimed("active", "other");
    let before_with_renewal: Vec<_> = fx
        .tasks()
        .list_by_project(&fx.project.id)
        .unwrap()
        .iter()
        .map(|t| format!("{t:?}"))
        .collect();
    let events_before = count_events(&fx);

    break_event_log(&fx);
    let tasks = fx.tasks();
    assert_failed("create", tasks.create(new_task(&fx.project.id, "new")));
    assert_failed(
        "update",
        tasks.update(&ready.id, status(TaskStatus::Blocked)),
    );
    assert_failed("delete", tasks.delete(&ready.id));
    assert_failed("claim", tasks.claim(&ready.id, &agent.id, LEASE));
    assert_failed(
        "claim_next",
        tasks.claim_next(&fx.project.id, &agent.id, "n", LEASE),
    );
    assert_failed("complete", tasks.complete(lease_of(&renewed)));
    assert_failed("release", tasks.release(lease_of(&renewed)));
    assert_failed(
        "add_dependency",
        tasks.add_dependency(&ready.id, &prerequisite.id),
    );
    assert_failed(
        "remove_dependency",
        tasks.remove_dependency(&waiting.id, &prerequisite.id),
    );
    fx.clock.advance(LEASE);
    assert_failed("recover_expired_leases", tasks.recover_expired_leases());
    restore_event_log(&fx);

    let after: Vec<_> = fx
        .tasks()
        .list_by_project(&fx.project.id)
        .unwrap()
        .iter()
        .map(|t| format!("{t:?}"))
        .collect();
    assert_eq!(
        after, before_with_renewal,
        "a task write outlived its event"
    );
    assert_eq!(
        fx.tasks().list_dependencies(&waiting.id).unwrap().len(),
        1,
        "the removed edge came back"
    );
    assert!(fx.tasks().list_dependencies(&ready.id).unwrap().is_empty());
    assert_eq!(count_events(&fx), events_before);
    assert_eq!(
        fx.projects()
            .find_by_id(&fx.project.id)
            .unwrap()
            .next_sequence,
        5,
        "a rolled-back create consumed a sequence number"
    );
}

#[test]
fn every_committed_write_has_exactly_its_events() {
    let fx = Fx::new();
    let agent = fx.agent("claude");
    let tasks = as_user(&fx);
    let a = tasks.create(new_task(&fx.project.id, "a")).unwrap();
    let b = tasks.create(new_task(&fx.project.id, "b")).unwrap();
    tasks.add_dependency(&b.id, &a.id).unwrap();
    let claimed = tasks.claim(&a.id, &agent.id, LEASE).unwrap();
    tasks.complete(lease_of(&claimed)).unwrap();
    let claimed = tasks.claim(&b.id, &agent.id, LEASE).unwrap();
    tasks.release(lease_of(&claimed)).unwrap();
    tasks.claim(&b.id, &agent.id, LEASE).unwrap();
    fx.clock.advance(LEASE);
    tasks.recover_expired_leases().unwrap();

    assert_eq!(
        types(&fx, &a),
        [
            EventType::TaskCreated,
            EventType::TaskClaimed,
            EventType::TaskCompleted
        ]
    );
    assert_eq!(
        types(&fx, &b),
        [
            EventType::TaskCreated,
            EventType::DependencyAdded,
            EventType::TaskClaimed,
            EventType::TaskReleased,
            EventType::TaskClaimed,
            EventType::LeaseExpired,
        ]
    );
    assert_eq!(count_events(&fx), 9);
}
