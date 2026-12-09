// `board.rs` implements `peg board`: it loads the project into the `tui` view types and
// reloads when another connection commits or a lease expires, so `tui` never touches the
// database.

use std::collections::HashMap;

use rusqlite::Connection;

use super::session::{Names, Session};
use super::{CliError, GlobalArgs};
use crate::error;
use crate::project::model::Project;
use crate::store::Store;
use crate::task::model::{BoardStatus, Task};
use crate::tui::view::{TaskDetail, TaskLink, TaskRow};
use crate::tui::{self, Board};

pub fn run(global: &GlobalArgs) -> Result<(), CliError> {
    let session = Session::open(global)?;
    let project = session.project()?;
    let (conn, store) = (&session.conn, session.store());
    let mut version = data_version(conn)?;
    let board = Board::new(load(store, &project)?);
    tui::run(board, || -> Result<_, CliError> {
        // Recovery commits on this connection, which `data_version` does not count. It
        // writes only when a lease expired, so an idle board never takes the write lock.
        let recovered = store.tasks().recover_expired_leases()? > 0;
        let current = data_version(conn)?;
        if current == version && !recovered {
            return Ok(None);
        }
        version = current;
        Ok(Some(load(store, &project)?))
    })
}

/// Returns SQLite's `data_version`, which changes when another connection commits.
fn data_version(conn: &Connection) -> error::Result<i64> {
    Ok(conn.query_row("PRAGMA data_version", [], |row| row.get(0))?)
}

/// Builds the details of every task in `project`. Tasks from other projects show their
/// stored status, since their prerequisites are not loaded. Names and tasks come from one
/// snapshot, so every task's project is in `names`.
fn load(store: Store, project: &Project) -> error::Result<Vec<TaskDetail>> {
    let (names, mut contexts) = store.snapshot(|| {
        let names = Names::load(store)?;
        Ok((names, store.task_service().project_contexts(&project.id)?))
    })?;
    for context in &mut contexts {
        context.prerequisites.sort_by_key(Task::is_finished);
    }
    let statuses: HashMap<&str, BoardStatus> = contexts
        .iter()
        .map(|c| (c.task.id.as_str(), c.status))
        .collect();

    let label = |task: &Task| names.short_key(task, &project.id);
    let status = |task: &Task| {
        statuses
            .get(task.id.as_str())
            .copied()
            .unwrap_or(task.status.into())
    };
    let row = |task: &Task, waiting_on: Vec<TaskLink>| TaskRow {
        key: task.id.clone(),
        label: label(task),
        title: task.title.clone(),
        status: status(task),
        assignee: names.assignee(task),
        waiting_on,
    };
    // Rows for this project's tasks, each listing its unfinished prerequisites.
    let rows: HashMap<&str, TaskRow> = contexts
        .iter()
        .map(|c| {
            let waiting_on = c
                .prerequisites
                .iter()
                .filter(|dep| !dep.is_finished())
                .map(|dep| TaskLink {
                    label: label(dep),
                    status: status(dep),
                })
                .collect();
            (c.task.id.as_str(), row(&c.task, waiting_on))
        })
        .collect();
    // A task from another project gets a row without its prerequisites.
    let row_of = |task: &Task| {
        rows.get(task.id.as_str())
            .cloned()
            .unwrap_or_else(|| row(task, Vec::new()))
    };

    let details = contexts
        .iter()
        .map(|c| {
            let own = label(&c.task);
            let blocking = c
                .dependents
                .iter()
                .map(|dependent| {
                    let mut row = row_of(dependent);
                    row.waiting_on.retain(|dep| dep.label != own);
                    row
                })
                .collect();
            TaskDetail {
                row: rows[c.task.id.as_str()].clone(),
                priority: c.task.priority,
                description: c.task.description.clone(),
                acceptance_criteria: c.task.acceptance_criteria.clone(),
                dependencies: c.prerequisites.iter().map(row_of).collect(),
                blocking,
            }
        })
        .collect();
    Ok(details)
}
