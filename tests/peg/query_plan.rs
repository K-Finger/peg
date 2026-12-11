//! These tests inspect SQLite query plans and count virtual machine steps for repository
//! statements. The step counts detect queries that use an index but still traverse most of its
//! entries.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use peg::project::model::UpdateProject;
use peg::task::model::{TaskStatus, UpdateTask};
use peg::task::repository::DEFAULT_READY_LIMIT;
use rusqlite::StatementStatus;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

use crate::common::{Fx, LEASE, lease_of, new_agent, new_project, status};

thread_local! {
    static STATEMENTS: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
    /// For each statement, the VM steps its counter last showed and the most one run took.
    static STEPS: RefCell<BTreeMap<String, (i32, i32)>> = const { RefCell::new(BTreeMap::new()) };
}

/// Captures traced SQL for inspection by the query-plan tests.
fn record(event: TraceEvent<'_>) {
    if let TraceEvent::Stmt(_, sql) = event {
        STATEMENTS.with(|s| s.borrow_mut().insert(sql.to_owned()));
    }
}

/// Records the VM steps of the run that just finished. SQLite counts steps for the life
/// of a prepared statement, so one run is the difference from the previous reading.
fn count_steps(event: TraceEvent<'_>) {
    if let TraceEvent::Profile(stmt, _) = event {
        let total = stmt.get_status(StatementStatus::VmStep);
        STEPS.with(|s| {
            let mut steps = s.borrow_mut();
            let (seen, worst) = steps.entry(stmt.sql().into_owned()).or_default();
            *worst = (*worst).max(total - *seen);
            *seen = total;
        });
    }
}

/// Calls every repository method once so the tracer sees every distinct statement.
fn exercise(fx: &Fx) {
    let (projects, agents, tasks) = (fx.projects(), fx.agents(), fx.tasks());
    let p = &fx.project.id;
    projects.create(new_project("QP")).unwrap();
    projects.list().unwrap();
    projects.find_by_prefix("PEG").unwrap();
    projects.find_by_id(p).unwrap();
    projects
        .update(
            p,
            UpdateProject {
                name: None,
                description: None,
            },
        )
        .unwrap();
    let agent = agents.register(new_agent("a", &["rust"])).unwrap();
    agents.heartbeat(&agent.id).unwrap();
    agents.find_by_id(&agent.id).unwrap();
    agents.find_by_name("a").unwrap();
    agents.list().unwrap();
    agents.list_capabilities(&agent.id).unwrap();
    agents.list_by_capability("rust").unwrap();
    agents.mark_stale_offline(60).unwrap();
    let parent = fx.task("parent");
    let child = fx.task_with("child", |t| t.parent_task_id = Some(parent.id.clone()));
    tasks.add_dependency(&child.id, &parent.id).unwrap();
    tasks.list_by_project(p).unwrap();
    tasks.find_by_display_id("PEG", 1).unwrap();
    tasks.list_ready(p, DEFAULT_READY_LIMIT).unwrap();
    tasks.list_awaiting_sign_off(p).unwrap();
    tasks.list_dependencies(&child.id).unwrap();
    tasks.list_dependents(&parent.id).unwrap();
    tasks.prerequisites_of(&[&child.id]).unwrap();
    tasks.dependents_of(&[&parent.id]).unwrap();
    tasks.find_by_ids(&[&child.id, &parent.id]).unwrap();
    tasks.list_subtasks(&parent.id).unwrap();
    tasks.history(&child.id, 10).unwrap();
    tasks.project_history(p, 10).unwrap();
    tasks.update(&child.id, UpdateTask::default()).unwrap();
    let claimed = tasks.claim(&parent.id, &agent.id, LEASE).unwrap();
    let _ = tasks.claim(&parent.id, "other", LEASE);
    let lease = lease_of(&claimed);
    tasks.renew(lease, LEASE).unwrap();
    tasks.complete(lease).unwrap();
    let next = tasks.claim_next(p, &agent.id, "n", LEASE).unwrap().unwrap();
    tasks.claim_next(p, &agent.id, "n", LEASE).unwrap();
    agents.delete(&agent.id).unwrap_err();
    tasks.release(lease_of(&next)).unwrap();
    tasks.recover_expired_leases().unwrap();
    tasks.remove_dependency(&child.id, &parent.id).unwrap();
    tasks.update(&parent.id, status(TaskStatus::Ready)).unwrap();
    tasks.delete(&child.id).unwrap();
    agents.delete("missing").unwrap();
    projects.delete("missing").unwrap();
}

/// Returns the detail column from SQLite's query plan for `sql`.
fn plan(fx: &Fx, sql: &str) -> Vec<String> {
    let mut stmt = fx
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap();
    // `raw_query` skips the parameter-count check, so EXPLAIN plans with NULL parameters.
    let mut rows = stmt.raw_query();
    let mut lines = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        lines.push(row.get(3).unwrap());
    }
    lines
}

/// Tables small enough to list in full: one row per project or registered agent. `u` and
/// `upstream` are the recursive CTE in `add_dependency`, `CONSTANT` is a constant row, and
/// `json_each` walks the list of IDs a batch lookup binds, not a table.
const SCANNABLE: &[&str] = &[
    "CONSTANT",
    "u",
    "upstream",
    "projects",
    "agents",
    "json_each",
];

/// Hot statements, the plan line each must contain, and whether its `ORDER BY` must come
/// from index order instead of a temp B-tree sort. A missing fragment means the SQL
/// changed and this table needs updating.
const EXPECTED: &[(&str, &str, bool)] = &[
    (
        "WHERE project_id = ?1 ORDER BY status",
        "idx_tasks_board (project_id=?)",
        true,
    ),
    (
        READY_SCAN,
        "idx_tasks_board (project_id=? AND status=?)",
        true,
    ),
    (
        "AND is_milestone = 1",
        "idx_tasks_milestones (project_id=? AND status=?)",
        true,
    ),
    (
        "lease_id = ?2 AND claimed_by = ?1",
        "idx_tasks_lease_id (lease_id=?)",
        false,
    ),
    (
        "WHERE parent_task_id = ?1",
        "idx_tasks_parent (parent_task_id=?)",
        true,
    ),
    (
        "WHERE status = 'active' AND lease_expires_at <=",
        "idx_tasks_lease_expiry",
        false,
    ),
    (
        "WHERE status = 'online' AND last_heartbeat_at",
        "idx_agents_heartbeat",
        false,
    ),
    (
        "SELECT task_id FROM task_dependencies WHERE depends_on_id = ?1",
        "idx_deps_reverse (depends_on_id=?)",
        false,
    ),
    (
        "DELETE FROM tasks",
        "idx_tasks_parent (parent_task_id=?)",
        false,
    ),
    (
        "FROM events WHERE task_id = ?1",
        "idx_events_task (task_id=?)",
        true,
    ),
    (
        "FROM events WHERE project_id = ?1 ORDER BY id DESC",
        "idx_events_stream (project_id=?)",
        true,
    ),
    // Deleting a task clears its events' task_id.
    ("DELETE FROM tasks", "idx_events_task (task_id=?)", false),
    ("DELETE FROM agents", "idx_events_agent (agent_id=?)", false),
    // Deleting a project cascades to its events.
    (
        "DELETE FROM projects",
        "idx_events_stream (project_id=?)",
        false,
    ),
    (
        "DELETE FROM agents",
        "idx_tasks_claimed_by (claimed_by=? AND status=?)",
        false,
    ),
];

#[test]
fn every_repository_statement_reads_through_an_index() {
    let mut fx = Fx::new();
    fx.conn
        .trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(record))
        .unwrap();
    exercise(&fx);
    fx.conn
        .trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)
        .unwrap();
    let statements: Vec<String> = STATEMENTS
        .with(|s| s.take())
        .into_iter()
        .filter(|sql| !sql.starts_with("BEGIN") && sql != "COMMIT")
        .collect();
    let plans: Vec<(&String, Vec<String>)> =
        statements.iter().map(|sql| (sql, plan(&fx, sql))).collect();

    for (sql, plan) in &plans {
        let scans: Vec<_> = plan
            .iter()
            .filter(|l| {
                l.strip_prefix("SCAN ")
                    .is_some_and(|t| !SCANNABLE.iter().any(|ok| t.split(' ').next() == Some(ok)))
            })
            .collect();
        assert!(scans.is_empty(), "full scan in {sql}: {plan:#?}");
    }
    for &(fragment, index, index_ordered) in EXPECTED {
        let (sql, plan) = plans
            .iter()
            .find(|(sql, _)| sql.contains(fragment))
            .unwrap_or_else(|| panic!("no statement contains {fragment:?}"));
        assert!(
            plan.iter().any(|l| l.contains(index)),
            "{sql} should use {index}: {plan:#?}"
        );
        let sorts = plan.iter().any(|l| l.starts_with("USE TEMP B-TREE"));
        assert!(
            !(index_ordered && sorts),
            "{sql} should be index-ordered: {plan:#?}"
        );
    }
}

/// Rows of each kind in the worst-case database. A statement that walks them takes
/// several VM steps per row, far past `STEP_BUDGET`.
const BULK: i64 = 3_000;

/// Most VM steps one statement may take on the worst-case database. A statement that
/// reaches its rows through the right index takes a few hundred at most.
const STEP_BUDGET: i32 = 1_500;

/// The whole-project list, which returns every task in the project.
const PROJECT_LIST: &str = "WHERE project_id = ?1 ORDER BY status";

/// The candidate scan behind `list_ready` and `claim_next`: every ready non-milestone task in
/// the project whose prerequisites are finished, in claim order, for the claim rules to judge.
const READY_SCAN: &str = "WHERE project_id = ?1 AND status = 'ready' AND is_milestone = 0";

/// Statements whose work grows with the data by design, exempt from `STEP_BUDGET`: the
/// project list, and the ready scan, which checks the prerequisites of every blocked task
/// ahead of the first ready one.
const UNBOUNDED: &[&str] = &[PROJECT_LIST, READY_SCAN];

/// Fills the database so a statement on the wrong index, or on none, has thousands of
/// rows to walk: an agent with a long history of done tasks chained by dependencies, as
/// many tasks blocked behind an unsigned milestone, an event per done task, and a
/// second project of the same size. `exercise` registers the same agent again, so its
/// claims run as the agent with the history.
fn fill_worst_case(fx: &Fx) {
    let agent = fx.agents().register(new_agent("a", &["rust"])).unwrap().id;
    let gate = fx.task_with("gate", |t| t.is_milestone = true).id;
    let other = fx.projects().create(new_project("BULK")).unwrap().id;
    let project = &fx.project.id;
    fx.conn
        .execute_batch(&format!(
            "CREATE TEMP TABLE numbers AS
                WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {BULK})
                SELECT i FROM n;
             INSERT INTO tasks (id, project_id, sequence_number, title, status, priority,
                                claimed_by, lease_id, created_at, updated_at, completed_at)
                SELECT 'done-' || i, '{project}', 1000000 + i, 'done', 'done', 0,
                       '{agent}', 'lease-' || i, 0, 0, 0 FROM numbers;
             INSERT INTO tasks (id, project_id, sequence_number, title, priority, created_at, updated_at)
                SELECT 'blocked-' || i, '{project}', 2000000 + i, 'blocked', 0, 0, 0 FROM numbers;
             INSERT INTO tasks (id, project_id, sequence_number, title, priority, created_at, updated_at)
                SELECT 'other-' || i, '{other}', i, 'other', 0, 0, 0 FROM numbers;
             INSERT INTO task_dependencies (id, task_id, depends_on_id, created_at)
                SELECT 'chain-' || i, 'done-' || i, 'done-' || (i - 1), 0 FROM numbers WHERE i > 1;
             INSERT INTO task_dependencies (id, task_id, depends_on_id, created_at)
                SELECT 'gate-' || i, 'blocked-' || i, '{gate}', 0 FROM numbers;
             INSERT INTO events (project_id, task_id, agent_id, actor, event_type, created_at)
                SELECT '{project}', 'done-' || i, '{agent}', 'a', 'task_completed', 0 FROM numbers;"
        ))
        .unwrap();
}

#[test]
fn no_statement_walks_the_bulk_of_a_full_database() {
    let mut fx = Fx::new();
    fill_worst_case(&fx);
    // Filling ran some of the statements. A newly prepared one counts its steps from zero.
    fx.conn.flush_prepared_statement_cache();
    fx.conn
        .trace_v2(TraceEventCodes::SQLITE_TRACE_PROFILE, Some(count_steps))
        .unwrap();
    exercise(&fx);
    // A new task that depends on the last task of the done chain. Its cycle check must
    // not walk the chain.
    let appended = fx.task("appended");
    fx.tasks()
        .add_dependency(&appended.id, &format!("done-{BULK}"))
        .unwrap();
    fx.conn
        .trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)
        .unwrap();
    let steps = STEPS.with(|s| s.take());

    // The project list walks every task. If it stays in budget, the database is too
    // small or the counter is not counting, and the check below proves nothing.
    let project_list = steps
        .iter()
        .find(|(sql, _)| sql.contains(PROJECT_LIST))
        .map(|(_, (_, worst))| *worst);
    assert!(
        project_list > Some(STEP_BUDGET),
        "the project list should exceed the step budget, took {project_list:?}"
    );
    let over: Vec<_> = steps
        .iter()
        .filter(|(sql, (_, worst))| {
            *worst > STEP_BUDGET && !UNBOUNDED.iter().any(|by_design| sql.contains(by_design))
        })
        .collect();
    assert!(
        over.is_empty(),
        "statements over {STEP_BUDGET} VM steps: {over:#?}"
    );
}
