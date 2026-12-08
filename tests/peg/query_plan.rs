// Verifies that every SQL statement issued by `ProjectRepository`, `AgentRepository`, and
// `TaskRepository` reaches rows through an index. The test traces each statement while
// exercising every repository method, then inspects `EXPLAIN QUERY PLAN` for full scans.

use std::cell::RefCell;
use std::collections::BTreeSet;

use peg::project::model::UpdateProject;
use peg::task::model::TaskStatus;
use peg::task::repository::DEFAULT_READY_LIMIT;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

use crate::common::{Fx, LEASE, new_agent, new_project, no_change, status};

thread_local! {
    static STATEMENTS: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

fn record(event: TraceEvent<'_>) {
    if let TraceEvent::Stmt(_, sql) = event {
        STATEMENTS.with(|s| s.borrow_mut().insert(sql.to_owned()));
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
    tasks.list_subtasks(&parent.id).unwrap();
    tasks.update(&child.id, no_change()).unwrap();
    let claimed = tasks.claim(&parent.id, &agent.id, LEASE).unwrap();
    let _ = tasks.claim(&parent.id, "other", LEASE);
    let lease = claimed.lease_id.as_deref().unwrap();
    tasks.renew(&parent.id, &agent.id, lease, LEASE).unwrap();
    tasks.complete(&parent.id, &agent.id, lease).unwrap();
    let next = tasks.claim_next(p, &agent.id, "n", LEASE).unwrap().unwrap();
    tasks.claim_next(p, &agent.id, "n", LEASE).unwrap();
    tasks
        .release(&next.id, &agent.id, next.lease_id.as_deref().unwrap())
        .unwrap();
    tasks.recover_expired_leases().unwrap();
    tasks.remove_dependency(&child.id, &parent.id).unwrap();
    tasks.update(&parent.id, status(TaskStatus::Todo)).unwrap();
    tasks.delete(&child.id).unwrap();
    agents.delete("missing").unwrap();
    projects.delete("missing").unwrap();
}

fn plan(fx: &Fx, sql: &str) -> Vec<String> {
    let mut stmt = fx
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap();
    // `raw_query` skips the parameter-count check; EXPLAIN plans with unbound (NULL) parameters.
    let mut rows = stmt.raw_query();
    let mut lines = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        lines.push(row.get(3).unwrap());
    }
    lines
}

/// Tables small enough to list in full: one row per project or registered agent. `u` and
/// `upstream` are the recursive CTE in `add_dependency`, and `CONSTANT` is a constant row.
const SCANNABLE: &[&str] = &["CONSTANT", "u", "upstream", "projects", "agents"];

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
        "t.status = 'todo' AND t.claimed_by IS NULL",
        "idx_tasks_board (project_id=? AND status=?)",
        true,
    ),
    (
        "ORDER BY t.priority, t.created_at LIMIT 1",
        "idx_tasks_board (project_id=? AND status=?)",
        true,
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
        "WHERE td.depends_on_id = ?1",
        "idx_deps_reverse (depends_on_id=?)",
        false,
    ),
    (
        "DELETE FROM tasks",
        "idx_tasks_parent (parent_task_id=?)",
        false,
    ),
    ("DELETE FROM agents", "idx_events_agent (agent_id=?)", false),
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
