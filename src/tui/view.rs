// `view.rs` defines the view model the panels draw: `TaskRow`, `TaskLink`, and `TaskDetail`.
// `cli::board` builds it from the database, so the panels never see domain types beyond
// `BoardStatus` and `Priority`.

use crate::task::model::{BoardStatus, Priority};

/// `TaskRow` is the slice of a task a list line displays.
#[derive(Debug, Clone)]
pub struct TaskRow {
    /// Identity of the task, such as its database ID. Selection and jumps match on it, so
    /// two tasks with the same label stay distinct.
    pub key: String,
    /// Short ID such as `#14`, or `API-3` for a task in another project.
    pub label: String,
    pub title: String,
    pub status: BoardStatus,
    /// Name of the agent holding the task, if any.
    pub assignee: Option<String>,
    /// Unfinished prerequisites, shown as `← #8, #24` when unassigned.
    pub waiting_on: Vec<TaskLink>,
}

/// `TaskLink` names another task by label, colored by its status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskLink {
    pub label: String,
    pub status: BoardStatus,
}

/// `TaskDetail` is everything the details panel shows about one task.
#[derive(Debug, Clone)]
pub struct TaskDetail {
    pub row: TaskRow,
    pub priority: Priority,
    pub description: Option<String>,
    pub acceptance_criteria: Option<String>,
    /// Prerequisites, unfinished first.
    pub dependencies: Vec<TaskRow>,
    /// Tasks that depend on this one, each `waiting_on` its other unfinished prerequisites.
    pub blocking: Vec<TaskRow>,
}
