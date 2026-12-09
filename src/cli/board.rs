// `peg board`: loads the default project's tasks and launches the TUI, reloading them
// whenever another connection commits or an expired lease is recovered. Turning
// repository rows into the panels' view data happens here so the `tui` module stays
// database-free.

use std::collections::HashMap;

use rusqlite::Connection;

use super::session::{Names, Session};
use super::{CliError, GlobalArgs};
use crate::error;
use crate::project::model::Project;
use crate::task::model::{Task, TaskStatus};
use crate::task::repository::TaskRepository;
use crate::tui::task_list::{TaskLink, TaskRow};
use crate::tui::{self, Board, task_details::TaskDetail};

pub fn run(global: &GlobalArgs) -> Result<(), CliError> {
    let session = Session::open(global)?;
    let project = session.project()?;
    let conn = &session.conn;
    let mut version = data_version(conn)?;
    let board = Board::new(load(conn, &project)?);
    tui::run(board, || -> Result<_, CliError> {
        // Recovery commits on this connection, which `data_version` does not count.
        let recovered = TaskRepository::new(conn).recover_expired_leases()? > 0;
        let current = data_version(conn)?;
        if current == version && !recovered {
            return Ok(None);
        }
        version = current;
        Ok(Some(load(conn, &project)?))
    })
}

/// SQLite's counter of commits made by other connections, which tells the board when its
/// data is stale without re-reading it.
fn data_version(conn: &Connection) -> error::Result<i64> {
    Ok(conn.query_row("PRAGMA data_version", [], |row| row.get(0))?)
}

/// Builds the details of every task in `project`, with the rows of its prerequisites and
/// of the tasks that depend on it. Each task of the project is shown under its
/// `board_status`, so Ready holds only claimable tasks; a task from another project shows
/// its stored status, since its prerequisites are not loaded.
fn load(conn: &Connection, project: &Project) -> error::Result<Vec<TaskDetail>> {
    let names = Names::load(conn)?;
    let repo = TaskRepository::new(conn);
    let tasks = repo.list_by_project(&project.id)?;
    let mut prerequisites: HashMap<String, Vec<Task>> = HashMap::new();
    for task in &tasks {
        let mut deps = repo.list_dependencies(&task.id)?;
        deps.sort_by_key(Task::is_finished);
        prerequisites.insert(task.id.clone(), deps);
    }
    let statuses: HashMap<String, TaskStatus> = tasks
        .iter()
        .map(|task| (task.id.clone(), task.board_status(&prerequisites[&task.id])))
        .collect();

    let label = |task: &Task| names.short_key(task, &project.id);
    let status = |task: &Task| statuses.get(&task.id).copied().unwrap_or(task.status);
    let row = |task: &Task, waiting_on: Vec<TaskLink>| TaskRow {
        id: label(task),
        title: task.title.clone(),
        status: status(task),
        assignee: names.assignee(task),
        waiting_on,
    };
    // Rows for this project's tasks, each listing its unfinished prerequisites.
    let rows: HashMap<String, TaskRow> = tasks
        .iter()
        .map(|task| {
            let waiting_on = prerequisites[&task.id]
                .iter()
                .filter(|dep| !dep.is_finished())
                .map(|dep| TaskLink {
                    id: label(dep),
                    status: status(dep),
                })
                .collect();
            (task.id.clone(), row(task, waiting_on))
        })
        .collect();
    // A task from another project gets a row without its prerequisites.
    let row_of = |task: &Task| {
        rows.get(&task.id)
            .cloned()
            .unwrap_or_else(|| row(task, Vec::new()))
    };

    tasks
        .iter()
        .map(|task| {
            let own = label(task);
            let blocking = repo
                .list_dependents(&task.id)?
                .iter()
                .map(|dependent| {
                    let mut row = row_of(dependent);
                    row.waiting_on.retain(|dep| dep.id != own);
                    row
                })
                .collect();
            Ok(TaskDetail {
                row: rows[&task.id].clone(),
                priority: task.priority,
                description: task.description.clone(),
                acceptance_criteria: task.acceptance_criteria.clone(),
                dependencies: prerequisites[&task.id].iter().map(row_of).collect(),
                blocking,
            })
        })
        .collect()
}
