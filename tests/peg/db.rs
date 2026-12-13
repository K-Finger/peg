//! These tests check SQLite connection setup, backups, error classification, and conversions
//! between stored values and domain types.

use std::time::{SystemTime, UNIX_EPOCH};

use peg::agent::model::AgentStatus;
use peg::agent::repository::AgentRepository;
use peg::error::{Error, Result};
use peg::project::model::UpdateProject;
use peg::project::repository::ProjectRepository;
use peg::task::model::{Actor, CreateTask, Priority, TaskStatus, UpdateTask};
use peg::task::repository::TaskRepository;
use rusqlite::Connection;
use rusqlite::limits::Limit;

use crate::common::{Fx, ManualClock, ids, new_agent, new_project, new_task, status, temp_db};

#[test]
fn open_reopens_existing_database_without_reapplying_schema() {
    let (_dir, path) = temp_db();

    let id = ProjectRepository::new(&peg::db::open(&path).unwrap())
        .create(new_project("PEG"))
        .unwrap()
        .id;
    let reopened = peg::db::open(&path).unwrap();
    let synchronous: i64 = reopened
        .pragma_query_value(None, "synchronous", |r| r.get(0))
        .unwrap();
    assert_eq!(synchronous, 2, "commits must fsync (synchronous = FULL)");

    assert_eq!(
        ProjectRepository::new(&reopened)
            .find_by_prefix("PEG")
            .unwrap()
            .id,
        id
    );
}

/// Rewrites the stored `tasks` definition to the one from before the `backlog` status, as a
/// database created by an older build has it.
fn remove_backlog_from_schema(conn: &Connection) {
    let version: i64 = conn
        .pragma_query_value(None, "schema_version", |r| r.get(0))
        .unwrap();
    conn.pragma_update(None, "writable_schema", true).unwrap();
    conn.execute(
        "UPDATE sqlite_master SET sql = replace(sql, '''backlog'', ', '')
         WHERE type = 'table' AND name = 'tasks'",
        [],
    )
    .unwrap();
    conn.pragma_update(None, "schema_version", version + 1)
        .unwrap();
    conn.pragma_update(None, "writable_schema", false).unwrap();
}

#[test]
fn open_rebuilds_an_old_tasks_table_to_allow_backlog_and_keeps_every_row() {
    let (_dir, path) = temp_db();
    let fx = Fx::with_conn(peg::db::open(&path).unwrap());
    let parent = fx.task("parent");
    let child = fx.task_with("child", |t| t.parent_task_id = Some(parent.id.clone()));
    let waiting = fx.task("waiting");
    fx.tasks().add_dependency(&waiting.id, &parent.id).unwrap();
    let claimed = fx.claimed("claimed", "codex");
    let index_count = |conn: &Connection| -> i64 {
        conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = 'tasks'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    let indexes = index_count(&fx.conn);
    remove_backlog_from_schema(&fx.conn);
    assert!(
        fx.tasks()
            .update(&waiting.id, status(TaskStatus::Backlog))
            .is_err(),
        "the old CHECK rejects backlog"
    );
    drop(fx);

    let conn = peg::db::open(&path).unwrap();
    let tasks = TaskRepository::new(&conn, &Actor::System);
    assert_eq!(index_count(&conn), indexes);
    assert_eq!(
        tasks.find_by_id(&child.id).unwrap().parent_task_id,
        Some(parent.id.clone())
    );
    assert_eq!(
        ids(&tasks.list_dependencies(&waiting.id).unwrap()),
        [parent.id.as_str()]
    );
    let held = tasks.find_by_id(&claimed.id).unwrap();
    assert_eq!(held.status, TaskStatus::Active);
    assert_eq!(held.lease_id, claimed.lease_id);
    let foreign_keys: i64 = conn
        .pragma_query_value(None, "foreign_keys", |r| r.get(0))
        .unwrap();
    assert_eq!(foreign_keys, 1, "the rebuild turns foreign keys back on");

    let moved = tasks
        .update(&waiting.id, status(TaskStatus::Backlog))
        .unwrap();
    assert_eq!(moved.status, TaskStatus::Backlog);
    // Reopening a rebuilt database leaves it alone.
    drop(conn);
    let conn = peg::db::open(&path).unwrap();
    assert_eq!(
        TaskRepository::new(&conn, &Actor::System)
            .find_by_id(&waiting.id)
            .unwrap()
            .status,
        TaskStatus::Backlog
    );
}

/// Rewrites the stored `tasks` definition to the one from before a human could take a task,
/// when every active task needed a lease.
fn require_lease_for_active_in_schema(conn: &Connection) {
    let version: i64 = conn
        .pragma_query_value(None, "schema_version", |r| r.get(0))
        .unwrap();
    conn.pragma_update(None, "writable_schema", true).unwrap();
    conn.execute(
        "UPDATE sqlite_master SET sql = replace(sql,
            'OR (lease_id IS NULL AND lease_expires_at IS NULL)', 'AND claimed_by IS NOT NULL')
         WHERE type = 'table' AND name = 'tasks'",
        [],
    )
    .unwrap();
    conn.pragma_update(None, "schema_version", version + 1)
        .unwrap();
    conn.pragma_update(None, "writable_schema", false).unwrap();
}

#[test]
fn open_rebuilds_an_old_tasks_table_to_let_a_human_take_a_task() {
    let (_dir, path) = temp_db();
    let fx = Fx::with_conn(peg::db::open(&path).unwrap());
    let task = fx.task("t");
    let claimed = fx.claimed("claimed", "codex");
    require_lease_for_active_in_schema(&fx.conn);
    assert!(
        fx.tasks()
            .update(&task.id, status(TaskStatus::Active))
            .is_err(),
        "the old CHECK requires a lease"
    );
    drop(fx);

    let conn = peg::db::open(&path).unwrap();
    let tasks = TaskRepository::new(&conn, &Actor::System);
    assert_eq!(
        tasks.find_by_id(&claimed.id).unwrap().lease_id,
        claimed.lease_id
    );
    let taken = tasks.update(&task.id, status(TaskStatus::Active)).unwrap();
    assert_eq!((taken.status, taken.lease_id), (TaskStatus::Active, None));
}

#[test]
fn open_and_backup_reject_a_blank_path() {
    let fx = Fx::new();

    let opened = peg::db::open(" ").map(drop);
    let backed_up = peg::db::backup(&fx.conn, "");

    for result in [opened, backed_up] {
        assert!(matches!(result, Err(Error::InvalidInput(_))), "{result:?}");
    }
}

#[test]
fn open_reports_database_error_for_unusable_paths() {
    // A directory cannot be opened; a file that is not a database fails applying the schema.
    let dir = tempfile::tempdir().unwrap();
    let garbage = dir.path().join("garbage.db");
    std::fs::write(&garbage, [0xA5; 1024]).unwrap();

    for path in [dir.path(), garbage.as_path()] {
        let result = peg::db::open(path.to_str().unwrap());

        assert!(
            matches!(result, Err(Error::Database(_))),
            "{path:?}: {result:?}"
        );
    }
}

#[test]
fn text_enums_round_trip_and_reject_unknown_strings() {
    for status in TaskStatus::ALL {
        assert_eq!(status.as_str().parse::<TaskStatus>().unwrap(), *status);
    }
    for status in AgentStatus::ALL {
        assert_eq!(status.as_str().parse::<AgentStatus>().unwrap(), *status);
    }
    assert!(matches!(
        "doing".parse::<TaskStatus>(),
        Err(Error::InvalidInput(_))
    ));
    assert!(matches!(
        "away".parse::<AgentStatus>(),
        Err(Error::InvalidInput(_))
    ));
}

#[test]
fn priority_maps_stored_integers_and_labels() {
    for (value, priority) in Priority::ALL.iter().enumerate() {
        assert_eq!(Priority::from_i64(value as i64), Some(*priority));
        assert_eq!(priority.label(), format!("P{value}"));
    }
    assert_eq!(Priority::from_i64(-1), None);
    assert_eq!(Priority::from_i64(4), None);
}

#[test]
fn corrupt_stored_values_fail_to_read_instead_of_defaulting() {
    let conn = Connection::open_in_memory().unwrap();
    let status = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, TaskStatus>(0).map(drop));
    let priority = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, Priority>(0).map(drop));

    assert!(status("SELECT 'doing'").is_err());
    assert!(status("SELECT 1").is_err());
    assert!(priority("SELECT 7").is_err());
    assert!(priority("SELECT 'P1'").is_err());

    // Rows written past the schema's CHECK constraints fail the repository reads that map them.
    let fx = Fx::new();
    let task = fx.task("t");
    let agent = fx.agent("a");
    let leased = fx.claimed("leased", "holder");
    let holder = leased.claimed_by.as_deref().unwrap();
    fx.conn
        .execute_batch(
            "PRAGMA ignore_check_constraints = ON;
             UPDATE tasks SET status = 'doing' WHERE title = 't';
             UPDATE agents SET status = 'away' WHERE name = 'holder';
             INSERT INTO capabilities (name) VALUES (x'00');",
        )
        .unwrap();
    fx.conn
        .execute(
            "INSERT INTO agent_capabilities (agent_id, capability_name) VALUES (?1, x'00')",
            [&agent.id],
        )
        .unwrap();
    assert_database_errors(vec![
        ("find_by_id", fx.tasks().find_by_id(&task.id).map(drop)),
        (
            "list_by_project",
            fx.tasks().list_by_project(&fx.project.id).map(drop),
        ),
        (
            "list_capabilities",
            fx.agents().list_capabilities(&agent.id).map(drop),
        ),
        ("agent delete", fx.agents().delete(holder).map(drop)),
    ]);
}

#[test]
fn schema_rejects_lease_and_completion_columns_that_contradict_the_status() {
    let fx = Fx::new();
    let task = fx.task("t");

    for sql in [
        "UPDATE tasks SET status = 'active', lease_id = 'l' WHERE id = ?1",
        "UPDATE tasks SET status = 'active', lease_expires_at = 1 WHERE id = ?1",
        "UPDATE tasks SET status = 'done' WHERE id = ?1",
        "UPDATE tasks SET lease_expires_at = 1 WHERE id = ?1",
        "UPDATE tasks SET completed_at = 1 WHERE id = ?1",
    ] {
        let err = fx.conn.execute(sql, [&task.id]).unwrap_err();
        assert_eq!(
            err.sqlite_error_code(),
            Some(rusqlite::ErrorCode::ConstraintViolation),
            "{sql}"
        );
    }
}

#[test]
fn default_constructors_stamp_rows_with_system_time() {
    let conn = peg::db::open_in_memory().unwrap();
    let unix_now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    };
    let before = unix_now();

    let project = ProjectRepository::new(&conn)
        .create(new_project("PEG"))
        .unwrap();
    let task = TaskRepository::new(&conn, &Actor::System)
        .create(new_task(&project.id, "t"))
        .unwrap();
    let agent = AgentRepository::new(&conn)
        .register(new_agent("a", &[]))
        .unwrap();

    let after = unix_now();
    for stamp in [project.created_at, task.created_at, agent.last_heartbeat_at] {
        assert!(
            (before..=after).contains(&stamp),
            "{stamp} outside {before}..={after}"
        );
    }
}

/// Asserts that each labeled outcome failed with `Error::Database`.
fn assert_database_errors(outcomes: Vec<(&str, Result<()>)>) {
    for (label, outcome) in outcomes {
        assert!(
            matches!(outcome, Err(Error::Database(_))),
            "{label}: {outcome:?}"
        );
    }
}

#[test]
fn storage_failures_surface_as_database_errors() {
    // Read-only mode lets statements prepare and then fails them when they write.
    let fx = Fx::new();
    let agent = fx.agent("a");
    fx.conn.pragma_update(None, "query_only", true).unwrap();
    assert_database_errors(vec![
        (
            "next_sequence",
            fx.projects().next_sequence(&fx.project.id).map(drop),
        ),
        ("heartbeat", fx.agents().heartbeat(&agent.id)),
    ]);

    // A connection without the schema fails every statement at prepare time. Calls that map
    // an empty result to `NotFound` or `Conflict` must not swallow these failures.
    let bare = Connection::open_in_memory().unwrap();
    let clock = ManualClock::new();
    let projects = ProjectRepository::with_clock(&bare, &clock);
    let agents = AgentRepository::with_clock(&bare, &clock);
    let tasks = TaskRepository::with_clock(&bare, &clock, &Actor::System);
    assert_database_errors(vec![
        (
            "project update",
            projects
                .update(
                    "p",
                    UpdateProject {
                        name: None,
                        description: None,
                    },
                )
                .map(drop),
        ),
        (
            "project create",
            projects.create(new_project("PEG")).map(drop),
        ),
        ("register", agents.register(new_agent("a", &[])).map(drop)),
        ("next_sequence", projects.next_sequence("p").map(drop)),
        ("find_by_prefix", projects.find_by_prefix("PEG").map(drop)),
        ("project find_by_id", projects.find_by_id("p").map(drop)),
        ("agent find_by_id", agents.find_by_id("a").map(drop)),
        ("find_by_name", agents.find_by_name("a").map(drop)),
        ("list_capabilities", agents.list_capabilities("a").map(drop)),
        (
            "mark_stale_offline",
            agents.mark_stale_offline(60).map(drop),
        ),
        (
            "find_by_display_id",
            tasks.find_by_display_id("PEG", 1).map(drop),
        ),
        ("task find_by_id", tasks.find_by_id("t").map(drop)),
        ("history", tasks.history("t", 10).map(drop)),
        ("list_by_project", tasks.list_by_project("p").map(drop)),
        (
            "create with client id",
            tasks
                .create(CreateTask {
                    id: Some("c".into()),
                    ..new_task("p", "t")
                })
                .map(drop),
        ),
        (
            "task update",
            tasks.update("t", UpdateTask::default()).map(drop),
        ),
        (
            "recover_expired_leases",
            tasks.recover_expired_leases().map(drop),
        ),
        ("add_dependency", tasks.add_dependency("a", "b").map(drop)),
        (
            "remove_dependency",
            tasks.remove_dependency("a", "b").map(drop),
        ),
        (
            "create with parent",
            tasks
                .create(CreateTask {
                    parent_task_id: Some("t".into()),
                    ..new_task("p", "t")
                })
                .map(drop),
        ),
        ("agent delete", agents.delete("a").map(drop)),
        ("claim", tasks.claim("t", "a", 30).map(drop)),
        ("claim_next", tasks.claim_next("p", "a", "l", 30).map(drop)),
    ]);
}

#[test]
fn statements_failing_after_prepare_surface_as_database_errors() {
    let fx = Fx::new();
    let (a, b) = (fx.task("a"), fx.task("b"));
    let agent = fx.agent("agent");

    // A view that raises while stepping fails the cycle check after it prepares.
    fx.conn
        .execute_batch(
            "ALTER TABLE task_dependencies RENAME TO moved;
             CREATE VIEW task_dependencies AS SELECT json('{') AS task_id, json('{') AS depends_on_id;",
        )
        .unwrap();
    let cycle_check = fx.tasks().add_dependency(&a.id, &b.id).map(drop);

    // IDs longer than SQLite's length limit fail to bind.
    fx.conn.set_limit(Limit::SQLITE_LIMIT_LENGTH, 8).unwrap();
    assert_database_errors(vec![
        ("cycle check", cycle_check),
        (
            "list_by_project",
            fx.tasks().list_by_project(&fx.project.id).map(drop),
        ),
        (
            "list_capabilities",
            fx.agents().list_capabilities(&agent.id).map(drop),
        ),
        (
            "create with parent",
            fx.tasks()
                .create(CreateTask {
                    parent_task_id: Some(a.id.clone()),
                    ..new_task(&fx.project.id, "child")
                })
                .map(drop),
        ),
    ]);
}

#[test]
fn backup_copies_committed_rows_and_refuses_to_overwrite() {
    let (_dir, path) = temp_db();
    let fx = Fx::new();
    let task = fx.task("t");

    peg::db::backup(&fx.conn, &path).unwrap();
    let restored = peg::db::open(&path).unwrap();

    assert_eq!(
        TaskRepository::new(&restored, &Actor::System)
            .find_by_id(&task.id)
            .unwrap()
            .title,
        "t"
    );
    assert!(matches!(
        peg::db::backup(&fx.conn, &path),
        Err(Error::Database(_))
    ));
}
