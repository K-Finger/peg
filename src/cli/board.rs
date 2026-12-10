//! The `peg board` handler supplies a project's tasks to the TUI. Its [`Database`] adapter applies
//! board commands and reloads the view after a commit or lease expiry.

use std::collections::HashMap;

use rusqlite::Connection;

use super::session::{Names, Session};
use super::{CliError, GlobalArgs};
use crate::db_context::DbContext;
use crate::error;
use crate::project::model::Project;
use crate::task::model::{BoardStatus, CreateTask, Priority, Task, TaskStatus, UpdateTask};
use crate::tui::view::{TaskDetail, TaskLink, TaskRow};
use crate::tui::{self, Board, Command, Source, TaskEdit};

/// Opens the selected project's board and connects it to the SQLite data source.
pub fn run(global: &GlobalArgs) -> Result<(), CliError> {
    let session = Session::open(global)?;
    let project = session.project()?;
    let db = session.db_context();
    let version = Some(data_version(db.conn)?);
    let board = Board::new(load(db, &project)?);
    tui::run(
        board,
        Database {
            db,
            project,
            version,
        },
    )
}

/// [`Database`] is the board's [`Source`]: one project read and written through `db`.
struct Database<'s> {
    db: DbContext<'s>,
    project: Project,
    /// `data_version` at the last load, or `None` to load on the next reload.
    version: Option<i64>,
}

impl Source for Database<'_> {
    type Error = CliError;

    fn reload(&mut self) -> Result<Option<Vec<TaskDetail>>, CliError> {
        // Recovery commits on this connection, which `data_version` does not count. It
        // writes only when a lease expired, so an idle board never takes the write lock.
        let recovered = self.db.tasks().recover_expired_leases()? > 0;
        let current = Some(data_version(self.db.conn)?);
        if current == self.version && !recovered {
            return Ok(None);
        }
        self.version = current;
        Ok(Some(load(self.db, &self.project)?))
    }

    fn apply(&mut self, command: Command) -> Result<Option<String>, CliError> {
        let created = match command {
            Command::DeleteTask { key } => {
                let deleted = self.db.tasks().delete(&key).map_err(|e| self.explain(e))?;
                if !deleted {
                    return Err(error::Error::NotFound(format!("task {key}").into()).into());
                }
                self.version = None;
                return Ok(None);
            }
            Command::EditTask { key, edit } => {
                let update = match edit {
                    TaskEdit::Text { started, edited } => {
                        self.db
                            .task_service()
                            .replace_text(&key, &started, &edited)
                            .map_err(|e| self.explain(e))?;
                        self.version = None;
                        return Ok(None);
                    }
                    TaskEdit::Title(title) => UpdateTask {
                        title: Some(title),
                        ..Default::default()
                    },
                    TaskEdit::Priority(priority) => UpdateTask {
                        priority: Some(priority),
                        ..Default::default()
                    },
                    TaskEdit::Status(status) => UpdateTask {
                        status: Some(status),
                        ..Default::default()
                    },
                };
                // A new status moves the task to another section, which the cursor follows.
                let moved = update.status.is_some();
                self.db
                    .tasks()
                    .update(&key, update)
                    .map_err(|e| self.explain(e))?;
                self.version = None;
                return Ok(moved.then_some(key));
            }
            Command::CreateTask { title } => {
                let input = CreateTask {
                    id: None,
                    project_id: self.project.id.clone(),
                    parent_task_id: None,
                    title,
                    description: None,
                    acceptance_criteria: None,
                    priority: Priority::Medium,
                    is_milestone: false,
                };
                self.db.task_service().create_in(input, TaskStatus::Backlog)
            }
            // The board loop runs the editor and sends its result as a text edit.
            Command::OpenEditor { .. } => return Ok(None),
        };
        let task = created.map_err(|e| self.explain(e))?;
        // This connection's own commits leave `data_version` unchanged, so force a load.
        self.version = None;
        Ok(Some(task.id))
    }
}

impl Database<'_> {
    /// Rewrites `e` to name tasks by key, as `peg task` errors do.
    fn explain(&self, e: error::Error) -> error::Error {
        match Names::load(self.db) {
            Ok(names) => names.explain(e, &self.db.tasks()),
            Err(_) => e,
        }
    }
}

/// Returns SQLite's `data_version`, which changes when another connection commits.
fn data_version(conn: &Connection) -> error::Result<i64> {
    Ok(conn.query_row("PRAGMA data_version", [], |row| row.get(0))?)
}

/// Builds the details of every task in `project`. Tasks from other projects show their
/// stored status, since their prerequisites are not loaded. Names and tasks come from one
/// snapshot, so every task's project is in `names`.
fn load(db: DbContext, project: &Project) -> error::Result<Vec<TaskDetail>> {
    let (names, mut contexts) = db.snapshot(|| {
        let names = Names::load(db)?;
        Ok((names, db.task_service().project_contexts(&project.id)?))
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
