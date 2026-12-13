//! These tests exercise task creation, updates, dependencies, and ready-task selection through
//! `TaskRepository`. The lease tests cover worker ownership.

use std::collections::HashMap;

use peg::error::{Error, Subject};
use peg::task::model::{BoardStatus, CreateTask, Priority, TaskStatus, UpdateTask};
use peg::task::repository::DEFAULT_READY_LIMIT;

use crate::common::{Fx, LEASE, T0, ids, lease_of, new_project, new_task, status};

#[test]
fn create_assigns_sequence_numbers_and_defaults() {
    let fx = Fx::new();

    let first = fx.task("first");
    let second = fx.task_with("second", |t| {
        t.description = Some("desc".into());
        t.acceptance_criteria = Some("passes".into());
        t.priority = Priority::Urgent;
        t.is_milestone = true;
    });

    assert_eq!(
        (first.display_id("PEG"), second.display_id("PEG")),
        ("PEG-1".into(), "PEG-2".into())
    );
    assert_eq!(
        (first.status, first.priority, first.is_milestone),
        (TaskStatus::Ready, Priority::Medium, false)
    );
    assert_eq!(
        (first.created_at, first.claimed_by, first.completed_at),
        (T0, None, None)
    );
    let stored = fx.tasks().find_by_id(&second.id).unwrap();
    assert_eq!(
        (
            stored.description.as_deref(),
            stored.acceptance_criteria.as_deref()
        ),
        (Some("desc"), Some("passes"))
    );
    assert_eq!(
        (stored.priority, stored.is_milestone),
        (Priority::Urgent, true)
    );
}

#[test]
fn failed_create_does_not_consume_a_sequence_number() {
    let fx = Fx::new();

    // A missing table fails the insert while preparing, after the sequence was bumped. This
    // runs first so the insert is not yet in the statement cache.
    fx.conn
        .execute_batch("ALTER TABLE tasks RENAME TO moved")
        .unwrap();
    let at_prepare = fx.tasks().create(new_task(&fx.project.id, "bad"));
    fx.conn
        .execute_batch("ALTER TABLE moved RENAME TO tasks")
        .unwrap();
    fx.task("first");
    let bad_parent = fx.tasks().create(CreateTask {
        parent_task_id: Some("missing".into()),
        ..new_task(&fx.project.id, "bad")
    });

    assert!(
        matches!(bad_parent, Err(Error::InvalidInput(_))),
        "{bad_parent:?}"
    );
    assert!(
        matches!(at_prepare, Err(Error::Database(_))),
        "{at_prepare:?}"
    );
    assert_eq!(fx.task("next").sequence_number, 2);
}

#[test]
fn create_rejects_parent_that_is_itself_or_in_another_project() {
    // A client ID equal to the parent ID passes the foreign key check, which SQLite runs
    // after the row exists, and would make the task its own subtask.
    let fx = Fx::new();
    let other = fx.projects().create(new_project("OTH")).unwrap();
    let foreign = fx.tasks().create(new_task(&other.id, "foreign")).unwrap();
    let with_parent = |id: Option<&str>, parent: &str| {
        fx.tasks().create(CreateTask {
            id: id.map(Into::into),
            parent_task_id: Some(parent.into()),
            ..new_task(&fx.project.id, "child")
        })
    };

    for (label, result) in [
        ("itself", with_parent(Some("self"), "self")),
        ("other project", with_parent(None, &foreign.id)),
    ] {
        assert!(
            matches!(result, Err(Error::InvalidInput(_))),
            "{label}: {result:?}"
        );
    }
    assert_eq!(fx.task("next").sequence_number, 1);
}

#[test]
fn create_and_update_reject_blank_titles() {
    let fx = Fx::new();
    let task = fx.task("t");

    for title in [
        "", "  	
",
    ] {
        let created = fx.tasks().create(new_task(&fx.project.id, title));
        let updated = fx.tasks().update(
            &task.id,
            UpdateTask {
                title: Some(title.into()),
                ..Default::default()
            },
        );

        assert!(
            matches!(created, Err(Error::InvalidInput(_))),
            "{created:?}"
        );
        assert!(
            matches!(updated, Err(Error::InvalidInput(_))),
            "{updated:?}"
        );
    }
    assert_eq!(fx.tasks().find_by_id(&task.id).unwrap().title, "t");
}

#[test]
fn repeated_create_with_client_id_returns_existing_task_without_new_sequence() {
    let fx = Fx::new();
    let input = || CreateTask {
        id: Some("client-1".into()),
        ..new_task(&fx.project.id, "t")
    };
    let first = fx.tasks().create(input()).unwrap();
    fx.clock.advance(5);

    let retried = fx.tasks().create(input()).unwrap();
    let reused = fx.tasks().create(CreateTask {
        id: Some("client-1".into()),
        ..new_task(&fx.project.id, "other")
    });
    let reflagged = fx.tasks().create(CreateTask {
        is_milestone: true,
        ..input()
    });

    assert_eq!((first.id.as_str(), first.sequence_number), ("client-1", 1));
    assert_eq!((retried.sequence_number, retried.created_at), (1, T0));
    assert!(matches!(reused, Err(Error::Conflict(_))), "{reused:?}");
    assert!(
        matches!(reflagged, Err(Error::Conflict(_))),
        "{reflagged:?}"
    );
    assert_eq!(fx.task("next").sequence_number, 2);
}

#[test]
fn create_in_missing_project_returns_not_found() {
    let fx = Fx::new();

    let result = fx.tasks().create(new_task("missing", "x"));

    assert!(matches!(result, Err(Error::NotFound(_))), "{result:?}");
}

#[test]
fn lookups_resolve_display_ids_and_report_missing_tasks() {
    let fx = Fx::new();
    let task = fx.task("target");

    assert_eq!(fx.tasks().find_by_display_id("PEG", 1).unwrap().id, task.id);
    assert!(matches!(
        fx.tasks().find_by_display_id("PEG", 2),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        fx.tasks().find_by_display_id("XYZ", 1),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        fx.tasks().find_by_id("missing"),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn list_by_project_orders_by_status_then_priority_and_excludes_other_projects() {
    let fx = Fx::new();
    let ready_low = fx.task_with("ready low", |t| t.priority = Priority::Low);
    let ready_high = fx.task_with("ready high", |t| t.priority = Priority::High);
    let done = fx.task("done");
    fx.tasks()
        .update(&done.id, status(TaskStatus::Done))
        .unwrap();
    let other = fx.projects().create(new_project("OTH")).unwrap();
    fx.tasks().create(new_task(&other.id, "elsewhere")).unwrap();

    let listed = fx.tasks().list_by_project(&fx.project.id).unwrap();

    // Status sorts by its stored text, so "done" precedes "ready".
    assert_eq!(
        ids(&listed),
        [done.id.as_str(), &ready_high.id, &ready_low.id]
    );
}

#[test]
fn list_ready_returns_unclaimed_ready_tasks_with_finished_dependencies() {
    let fx = Fx::new();
    let tasks = fx.tasks();
    let done = fx.task("done");
    let canceled = fx.task("canceled");
    let blocker = fx.task_with("blocker", |t| t.priority = Priority::Low);
    let after_finished = fx.task_with("after finished", |t| t.priority = Priority::Urgent);
    let after_blocker = fx.task("after blocker");
    let claimed = fx.claimed("claimed", "agent");
    let blocked = fx.task("blocked");
    tasks.update(&done.id, status(TaskStatus::Done)).unwrap();
    tasks
        .update(&canceled.id, status(TaskStatus::Canceled))
        .unwrap();
    tasks
        .update(&blocked.id, status(TaskStatus::Blocked))
        .unwrap();
    tasks.add_dependency(&after_finished.id, &done.id).unwrap();
    tasks
        .add_dependency(&after_finished.id, &canceled.id)
        .unwrap();
    tasks
        .add_dependency(&after_blocker.id, &blocker.id)
        .unwrap();

    let ready = tasks
        .list_ready(&fx.project.id, DEFAULT_READY_LIMIT)
        .unwrap();

    assert_eq!(ids(&ready), [after_finished.id.as_str(), &blocker.id]);
    assert!(!ids(&ready).contains(&claimed.id.as_str()));
}

#[test]
fn list_ready_returns_at_most_limit_tasks_in_ready_order() {
    let fx = Fx::new();
    let low = fx.task_with("low", |t| t.priority = Priority::Low);
    let urgent = fx.task_with("urgent", |t| t.priority = Priority::Urgent);
    fx.task("medium");

    let page = fx.tasks().list_ready(&fx.project.id, 2).unwrap();
    let all = fx.tasks().list_ready(&fx.project.id, 10).unwrap();

    assert_eq!(page.len(), 2);
    assert_eq!(page[0].id, urgent.id);
    assert_eq!(all.last().unwrap().id, low.id);
}

#[test]
fn list_awaiting_sign_off_returns_ready_milestones_with_finished_prerequisites() {
    let fx = Fx::new();
    let tasks = fx.tasks();
    let prereq = fx.task("release notes");
    let waiting = fx.task_with("v0.1 approved", |t| {
        t.is_milestone = true;
        t.priority = Priority::High;
    });
    let unblocked = fx.task_with("design approved", |t| t.is_milestone = true);
    let signed_off = fx.task_with("kickoff approved", |t| t.is_milestone = true);
    tasks.add_dependency(&waiting.id, &prereq.id).unwrap();
    tasks
        .update(&signed_off.id, status(TaskStatus::Done))
        .unwrap();

    let before = tasks.list_awaiting_sign_off(&fx.project.id).unwrap();
    tasks.update(&prereq.id, status(TaskStatus::Done)).unwrap();
    let after = tasks.list_awaiting_sign_off(&fx.project.id).unwrap();

    assert_eq!(ids(&before), [unblocked.id.as_str()]);
    assert_eq!(ids(&after), [waiting.id.as_str(), &unblocked.id]);
}

/// Builds tasks covering each way a task can be claimable or not: every status, a claimed
/// task, milestones, and prerequisites that are done, canceled, a canceled milestone, or
/// in review. Returns their IDs by title.
fn mixed_tasks(fx: &Fx) -> HashMap<&'static str, String> {
    let tasks = fx.tasks();
    let mut ids = HashMap::new();
    for (title, milestone) in [
        ("done", false),
        ("canceled", false),
        ("rejected milestone", true),
        ("reviewing", false),
        ("parked", false),
        ("after done", false),
        ("after canceled", false),
        ("after rejected milestone", false),
        ("after review", false),
        ("sign-off", true),
        ("sign-off waiting", true),
    ] {
        ids.insert(
            title,
            fx.task_with(title, |t| t.is_milestone = milestone).id,
        );
    }
    ids.insert("claimed", fx.claimed("claimed", "agent").id);
    // Edges come first: a canceled milestone accepts no new dependents.
    for (title, prerequisite) in [
        ("after done", "done"),
        ("after canceled", "canceled"),
        ("after rejected milestone", "rejected milestone"),
        ("after review", "reviewing"),
        ("sign-off", "done"),
        ("sign-off waiting", "reviewing"),
    ] {
        tasks
            .add_dependency(&ids[title], &ids[prerequisite])
            .unwrap();
    }
    for (title, to) in [
        ("done", TaskStatus::Done),
        ("canceled", TaskStatus::Canceled),
        ("rejected milestone", TaskStatus::Canceled),
        ("reviewing", TaskStatus::InReview),
        ("parked", TaskStatus::Blocked),
    ] {
        tasks.update(&ids[title], status(to)).unwrap();
    }
    ids
}

#[test]
fn board_status_blocks_on_unfinished_prerequisites_and_agrees_with_ready_queries() {
    let fx = Fx::new();
    let by_title = mixed_tasks(&fx);
    let tasks = fx.tasks();
    let board_status = |id: &str| {
        let task = tasks.find_by_id(id).unwrap();
        task.board_status(&tasks.list_dependencies(id).unwrap())
    };
    for (title, want) in [
        ("after done", BoardStatus::Ready),
        ("after canceled", BoardStatus::Ready),
        ("after rejected milestone", BoardStatus::Blocked),
        ("after review", BoardStatus::Blocked),
        ("sign-off", BoardStatus::InReview),
        ("sign-off waiting", BoardStatus::Blocked),
        ("claimed", BoardStatus::Active),
        ("parked", BoardStatus::Blocked),
        ("reviewing", BoardStatus::InReview),
    ] {
        assert_eq!(board_status(&by_title[title]), want, "{title}");
    }

    // Ready on the board is exactly what agents can claim, and a ready milestone shows as
    // in review exactly when it awaits sign-off.
    let all = tasks.list_by_project(&fx.project.id).unwrap();
    let ready = tasks
        .list_ready(&fx.project.id, DEFAULT_READY_LIMIT)
        .unwrap();
    let awaiting = tasks.list_awaiting_sign_off(&fx.project.id).unwrap();
    for task in &all {
        let shown = board_status(&task.id);
        let in_ready = ids(&ready).contains(&task.id.as_str());
        assert_eq!(shown == BoardStatus::Ready, in_ready, "{}", task.title);
        let in_awaiting = ids(&awaiting).contains(&task.id.as_str());
        let milestone_in_review =
            task.status == TaskStatus::Ready && shown == BoardStatus::InReview;
        assert_eq!(milestone_in_review, in_awaiting, "{}", task.title);
    }
}

#[test]
fn update_writes_only_given_fields() {
    let fx = Fx::new();
    let task = fx.task_with("old", |t| t.description = Some("keep".into()));
    fx.clock.advance(5);

    let updated = fx
        .tasks()
        .update(
            &task.id,
            UpdateTask {
                title: Some("new".into()),
                acceptance_criteria: Some(Some("ok".into())),
                priority: Some(Priority::High),
                is_milestone: Some(true),
                git_branch: Some(Some("feat".into())),
                git_worktree: Some(Some("/wt".into())),
                ..Default::default()
            },
        )
        .unwrap();
    let cleared = fx
        .tasks()
        .update(
            &task.id,
            UpdateTask {
                description: Some(None),
                ..Default::default()
            },
        )
        .unwrap();

    assert_eq!(
        (updated.title.as_str(), updated.description.as_deref()),
        ("new", Some("keep"))
    );
    assert_eq!(
        (
            updated.acceptance_criteria.as_deref(),
            updated.priority,
            updated.is_milestone
        ),
        (Some("ok"), Priority::High, true)
    );
    assert_eq!(
        (
            updated.git_branch.as_deref(),
            updated.git_worktree.as_deref()
        ),
        (Some("feat"), Some("/wt"))
    );
    assert_eq!(
        (updated.status, updated.updated_at),
        (TaskStatus::Ready, T0 + 5)
    );
    assert_eq!((cleared.title.as_str(), cleared.description), ("new", None));
}

#[test]
fn update_rejects_missing_task() {
    let fx = Fx::new();

    assert!(matches!(
        fx.tasks().update("missing", UpdateTask::default()),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn a_human_takes_a_task_by_setting_it_active_without_a_lease() {
    let fx = Fx::new();
    let task = fx.task("t");

    let taken = fx
        .tasks()
        .update(&task.id, status(TaskStatus::Active))
        .unwrap();

    assert_eq!(taken.status, TaskStatus::Active);
    assert_eq!(
        (taken.claimed_by, taken.lease_id, taken.lease_expires_at),
        (None, None, None)
    );
    assert!(matches!(
        fx.tasks().claim(&task.id, &fx.agent("codex").id, LEASE),
        Err(Error::Conflict(_))
    ));
    // Without a lease, recovery never returns the task to ready.
    fx.clock.advance(LEASE * 10);
    fx.tasks().recover_expired_leases().unwrap();
    assert_eq!(
        fx.tasks().find_by_id(&task.id).unwrap().status,
        TaskStatus::Active
    );
}

#[test]
fn a_human_cannot_take_a_task_with_unfinished_prerequisites() {
    let fx = Fx::new();
    let prerequisite = fx.task("first");
    let task = fx.task("second");
    fx.tasks()
        .add_dependency(&task.id, &prerequisite.id)
        .unwrap();

    assert!(matches!(
        fx.tasks().update(&task.id, status(TaskStatus::Active)),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn completed_at_is_stamped_once_and_cleared_on_reopen() {
    let fx = Fx::new();
    let task = fx.task("t");

    let done = fx
        .tasks()
        .update(&task.id, status(TaskStatus::Done))
        .unwrap();
    fx.clock.advance(10);
    let done_again = fx
        .tasks()
        .update(&task.id, status(TaskStatus::Done))
        .unwrap();
    let reopened = fx
        .tasks()
        .update(&task.id, status(TaskStatus::Ready))
        .unwrap();

    assert_eq!(
        (done.completed_at, done_again.completed_at),
        (Some(T0), Some(T0))
    );
    assert_eq!(
        (reopened.status, reopened.completed_at),
        (TaskStatus::Ready, None)
    );
}

#[test]
fn update_without_status_preserves_a_live_claim() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "agent");

    let renamed = fx
        .tasks()
        .update(
            &claimed.id,
            UpdateTask {
                title: Some("renamed".into()),
                ..Default::default()
            },
        )
        .unwrap();

    assert_eq!(renamed.status, TaskStatus::Active);
    assert_eq!(
        (
            renamed.claimed_by,
            renamed.lease_id,
            renamed.lease_expires_at
        ),
        (claimed.claimed_by, claimed.lease_id, Some(T0 + LEASE))
    );
}

#[test]
fn status_change_ends_lease_and_return_to_ready_unassigns() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "first");

    let review = fx
        .tasks()
        .update(&claimed.id, status(TaskStatus::InReview))
        .unwrap();
    let ready = fx
        .tasks()
        .update(&claimed.id, status(TaskStatus::Ready))
        .unwrap();
    let second = fx.agent("second");

    assert_eq!(
        (
            review.claimed_by.as_ref(),
            review.lease_id,
            review.lease_expires_at
        ),
        (claimed.claimed_by.as_ref(), None, None)
    );
    assert_eq!(ready.claimed_by, None);
    assert_eq!(
        fx.tasks()
            .claim(&claimed.id, &second.id, LEASE)
            .unwrap()
            .claimed_by,
        Some(second.id)
    );
}

#[test]
fn update_to_the_current_status_keeps_the_lease() {
    // Re-applying `done`, as a TUI move can, must not void the lease that an agent's
    // retried completion presents.
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");
    let lease = lease_of(&claimed);
    fx.tasks().complete(lease).unwrap();

    let redone = fx
        .tasks()
        .update(&claimed.id, status(TaskStatus::Done))
        .unwrap();

    assert_eq!(redone.lease_id.as_deref(), Some(lease.lease_id));
    assert_eq!(fx.tasks().complete(lease).unwrap().status, TaskStatus::Done);
}

#[test]
fn milestone_sign_off_is_rejected_until_its_prerequisites_finish() {
    let fx = Fx::new();
    let tasks = fx.tasks();
    let prerequisite = fx.task("release notes");
    let milestone = fx.task_with("v0.1 approved", |t| t.is_milestone = true);
    tasks
        .add_dependency(&milestone.id, &prerequisite.id)
        .unwrap();

    let early = tasks.update(&milestone.id, status(TaskStatus::Done));
    let renamed = tasks
        .update(
            &milestone.id,
            UpdateTask {
                title: Some("v0.1 signed off".into()),
                ..Default::default()
            },
        )
        .unwrap();
    tasks
        .update(&prerequisite.id, status(TaskStatus::Done))
        .unwrap();
    let signed_off = tasks
        .update(&milestone.id, status(TaskStatus::Done))
        .unwrap();

    assert!(matches!(early, Err(Error::Conflict(_))), "{early:?}");
    assert_eq!(renamed.status, TaskStatus::Ready);
    assert_eq!(signed_off.status, TaskStatus::Done);
}

#[test]
fn active_task_cannot_become_a_milestone_until_its_status_changes() {
    let fx = Fx::new();
    let tasks = fx.tasks();
    let claimed = fx.claimed("t", "agent");
    let lease = lease_of(&claimed);

    let while_active = tasks.update(
        &claimed.id,
        UpdateTask {
            is_milestone: Some(true),
            ..Default::default()
        },
    );
    let moved = tasks
        .update(
            &claimed.id,
            UpdateTask {
                is_milestone: Some(true),
                status: Some(TaskStatus::Ready),
                ..Default::default()
            },
        )
        .unwrap();
    let completion = tasks.complete(lease);

    assert!(
        matches!(while_active, Err(Error::Conflict(_))),
        "{while_active:?}"
    );
    assert_eq!(
        (moved.is_milestone, moved.status),
        (true, TaskStatus::Ready)
    );
    assert!(
        matches!(completion, Err(Error::Conflict(_))),
        "{completion:?}"
    );
}

#[test]
fn dependencies_are_listed_in_both_directions_and_removable() {
    let fx = Fx::new();
    let base = fx.task("base");
    let low = fx.task_with("low", |t| t.priority = Priority::Low);
    let high = fx.task_with("high", |t| t.priority = Priority::High);
    let edge = fx.tasks().add_dependency(&high.id, &base.id).unwrap();
    fx.tasks().add_dependency(&low.id, &base.id).unwrap();

    assert_eq!(
        (
            edge.task_id.as_str(),
            edge.depends_on_id.as_str(),
            edge.created_at
        ),
        (high.id.as_str(), base.id.as_str(), T0)
    );
    assert_eq!(
        ids(&fx.tasks().list_dependents(&base.id).unwrap()),
        [high.id.as_str(), &low.id]
    );
    assert_eq!(
        ids(&fx.tasks().list_dependencies(&high.id).unwrap()),
        [base.id.as_str()]
    );
    assert!(fx.tasks().remove_dependency(&high.id, &base.id).unwrap());
    assert!(!fx.tasks().remove_dependency(&high.id, &base.id).unwrap());
    assert!(fx.tasks().list_dependencies(&high.id).unwrap().is_empty());
}

#[test]
fn add_dependency_rejects_invalid_edges() {
    let fx = Fx::new();
    let a = fx.task("a");
    let b = fx.task("b");
    fx.tasks().add_dependency(&b.id, &a.id).unwrap();

    assert!(matches!(
        fx.tasks().add_dependency(&a.id, &a.id),
        Err(Error::InvalidInput(_))
    ));
    assert!(matches!(
        fx.tasks().add_dependency(&b.id, "missing"),
        Err(Error::InvalidInput(_))
    ));
    // Deferred foreign keys move the same rejection from the insert to COMMIT.
    fx.conn
        .pragma_update(None, "defer_foreign_keys", true)
        .unwrap();
    assert!(matches!(
        fx.tasks().add_dependency(&b.id, "missing"),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(ids(&fx.tasks().list_dependencies(&b.id).unwrap()), [&a.id]);
}

#[test]
fn repeated_add_dependency_returns_the_existing_edge() {
    let fx = Fx::new();
    let (a, b) = (fx.task("a"), fx.task("b"));
    let edge = fx.tasks().add_dependency(&b.id, &a.id).unwrap();
    fx.clock.advance(5);

    let retried = fx.tasks().add_dependency(&b.id, &a.id).unwrap();

    assert_eq!((retried.id, retried.created_at), (edge.id, T0));
    assert_eq!(fx.tasks().list_dependencies(&b.id).unwrap().len(), 1);
}

#[test]
fn add_dependency_rejects_transitive_cycle_but_allows_diamond() {
    let fx = Fx::new();
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|t| fx.task(t));
    let tasks = fx.tasks();
    // d -> b -> a and d -> c -> a form a diamond: a shared ancestor, no cycle.
    tasks.add_dependency(&b.id, &a.id).unwrap();
    tasks.add_dependency(&c.id, &a.id).unwrap();
    tasks.add_dependency(&d.id, &b.id).unwrap();

    assert!(tasks.add_dependency(&d.id, &c.id).is_ok());
    assert!(matches!(
        tasks.add_dependency(&a.id, &d.id),
        Err(Error::CyclicDependency)
    ));
}

#[test]
fn delete_cascades_dependencies_and_is_refused_for_parents() {
    let fx = Fx::new();
    let parent = fx.task("parent");
    let child = fx.task_with("child", |t| t.parent_task_id = Some(parent.id.clone()));
    let dependent = fx.task("dependent");
    fx.tasks().add_dependency(&dependent.id, &child.id).unwrap();

    assert!(matches!(
        fx.tasks().delete(&parent.id),
        Err(Error::Conflict(_))
    ));
    assert!(
        matches!(fx.tasks().delete(&child.id), Err(Error::Conflict(_))),
        "deleting an unfinished prerequisite would unblock its dependent"
    );
    fx.tasks()
        .update(&child.id, status(TaskStatus::Canceled))
        .unwrap();
    assert!(fx.tasks().delete(&child.id).unwrap());
    assert!(!fx.tasks().delete(&child.id).unwrap());
    assert!(
        fx.tasks()
            .list_dependencies(&dependent.id)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn delete_is_refused_for_an_active_task() {
    let fx = Fx::new();
    let claimed = fx.claimed("t", "a");

    let refused = fx.tasks().delete(&claimed.id);
    fx.tasks()
        .update(&claimed.id, status(TaskStatus::Ready))
        .unwrap();
    let deleted = fx.tasks().delete(&claimed.id).unwrap();

    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
    assert!(deleted);
}

#[test]
fn delete_is_refused_for_a_milestone_with_dependents() {
    let fx = Fx::new();
    let tasks = fx.tasks();
    let milestone = fx.task_with("v0.1 approved", |t| t.is_milestone = true);
    let after = fx.task("after release");
    tasks.add_dependency(&after.id, &milestone.id).unwrap();

    let refused = tasks.delete(&milestone.id);
    tasks.remove_dependency(&after.id, &milestone.id).unwrap();
    let deleted = tasks.delete(&milestone.id).unwrap();

    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
    assert!(deleted);
}

#[test]
fn list_subtasks_orders_children_by_priority() {
    let fx = Fx::new();
    let parent = fx.task("parent");
    let child = |title, priority| {
        fx.task_with(title, |t| {
            t.parent_task_id = Some(parent.id.clone());
            t.priority = priority;
        })
    };
    let low = child("low", Priority::Low);
    let urgent = child("urgent", Priority::Urgent);
    fx.task("unrelated");

    assert_eq!(
        ids(&fx.tasks().list_subtasks(&parent.id).unwrap()),
        [urgent.id.as_str(), &low.id]
    );
}

#[test]
fn errors_keep_their_subject_apart_so_callers_can_name_it() {
    let fx = Fx::new();
    let a = fx.task("a");

    let missing = fx.tasks().add_dependency(&a.id, "gone").unwrap_err();
    let Error::InvalidInput(detail) = &missing else {
        panic!("{missing:?}");
    };
    assert_eq!(detail.subject, Some(Subject::Task("gone".into())));
    assert_eq!(
        missing.to_string(),
        "invalid input: task 'gone' does not exist"
    );
    let renamed = missing.rename_subjects(|subject| match subject {
        Subject::Task(id) => format!("<{id}>"),
        other => panic!("{other:?}"),
    });
    assert_eq!(
        renamed.to_string(),
        "invalid input: task <gone> does not exist"
    );

    let not_found = fx.tasks().find_by_id("gone").unwrap_err();
    assert_eq!(not_found.to_string(), "not found: task 'gone'");

    let held = Error::HeldBy {
        task_id: a.id.clone(),
        agent_id: "agent-id".into(),
    }
    .rename_subjects(|subject| match subject {
        Subject::Task(_) => "PEG-1".into(),
        Subject::Agent(_) => "claude".into(),
        other => panic!("{other:?}"),
    });
    assert_eq!(held.to_string(), "conflict: task PEG-1 is held by claude");
}

#[test]
fn find_by_ids_loads_every_existing_task_in_one_call() {
    let fx = Fx::new();
    let (a, b) = (fx.task("a"), fx.task("b"));

    let found = fx.tasks().find_by_ids(&[&a.id, &b.id, "gone"]).unwrap();

    assert_eq!(found.len(), 2);
    assert_eq!(found[&a.id].title, "a");
    assert_eq!(found[&b.id].title, "b");
}
