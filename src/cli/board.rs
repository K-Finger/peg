// `peg board`: loads the default project's tasks and launches the TUI, reloading them
// whenever another connection commits. Turning repository rows into the panels' view
// data happens here so the `tui` module stays database-free.

use std::collections::HashMap;

use rusqlite::Connection;

use super::{CliError, GlobalArgs};
use crate::agent::repository::AgentRepository;
use crate::db;
use crate::error;
use crate::project::repository::ProjectRepository;
use crate::task::model::{Task, TaskStatus};
use crate::task::repository::TaskRepository;
use crate::tui::task_list::{TaskRef, TaskRow};
use crate::tui::{self, Board, task_details::TaskDetail};

pub fn run(global: &GlobalArgs) -> Result<(), CliError> {
    let path = global.db.as_ref().ok_or(CliError::MissingOption("--db"))?;
    let prefix = global
        .project
        .as_deref()
        .ok_or(CliError::MissingOption("--project"))?;
    let conn = db::open(&path.to_string_lossy())?;
    let mut version = data_version(&conn)?;
    let board = Board::new(load(&conn, prefix)?);
    tui::run(board, || -> Result<_, CliError> {
        let current = data_version(&conn)?;
        if current == version {
            return Ok(None);
        }
        version = current;
        Ok(Some(load(&conn, prefix)?))
    })
}

/// SQLite's counter of commits made by other connections, which tells the board when its
/// data is stale without re-reading it.
fn data_version(conn: &Connection) -> error::Result<i64> {
    Ok(conn.query_row("PRAGMA data_version", [], |row| row.get(0))?)
}

/// Builds the details of every task in the project, with the rows of its prerequisites
/// and of the tasks that depend on it. Each task of the project is shown under its
/// `board_status`, so Ready holds only claimable tasks; a task from another project shows
/// its stored status, since its prerequisites are not loaded.
fn load(conn: &Connection, prefix: &str) -> error::Result<Vec<TaskDetail>> {
    let project = ProjectRepository::new(conn).find_by_prefix(prefix)?;
    let agents: HashMap<String, String> = AgentRepository::new(conn)
        .list()?
        .into_iter()
        .map(|a| (a.id, a.name))
        .collect();
    let prefixes: HashMap<String, String> = ProjectRepository::new(conn)
        .list()?
        .into_iter()
        .map(|p| (p.id, p.prefix))
        .collect();
    let label = |task: &Task| match prefixes.get(&task.project_id) {
        Some(prefix) if task.project_id != project.id => task.display_id(prefix),
        _ => format!("#{}", task.sequence_number),
    };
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
    let status = |task: &Task| statuses.get(&task.id).copied().unwrap_or(task.status);
    let task_ref = |task: &Task| TaskRef {
        id: label(task),
        status: status(task),
    };
    let row = |task: &Task, waiting_on: Vec<TaskRef>| TaskRow {
        id: label(task),
        title: task.title.clone(),
        status: status(task),
        assignee: task
            .claimed_by
            .as_ref()
            .and_then(|id| agents.get(id).cloned()),
        waiting_on,
    };
    // Rows for this project's tasks, each listing its unfinished prerequisites.
    let rows: HashMap<String, TaskRow> = tasks
        .iter()
        .map(|task| {
            let waiting_on = prerequisites[&task.id]
                .iter()
                .filter(|dep| !dep.is_finished())
                .map(&task_ref)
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
