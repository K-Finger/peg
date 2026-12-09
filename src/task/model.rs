// Task domain model. `TaskRepository` in `repository.rs` persists and queries these types.
// Tasks are the core work unit, owned by a project and identified by a display ID like PEG-14.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::Serialize;

use super::rules::prerequisites_finished;
use crate::db::sql_enum;

sql_enum! {
    /// `TaskStatus` lists the task lifecycle states. `TaskRepository` owns the transitions:
    /// only `claim` enters `Active`, and leaving `Active` ends the lease.
    pub enum TaskStatus {
        Todo => "todo",
        Active => "active",
        InReview => "in_review",
        Blocked => "blocked",
        Done => "done",
        Canceled => "canceled",
    }
}

impl TaskStatus {
    /// Whether the task has left the workflow, done or canceled. Unlike
    /// `Task::is_finished` this ignores milestones: a canceled milestone is closed but
    /// still blocks its dependents.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Canceled)
    }
}

/// Priority levels. Lower values are higher priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Priority {
    Urgent = 0,
    High = 1,
    Medium = 2,
    Low = 3,
}

impl Priority {
    /// Every priority, indexed by its stored integer value.
    pub const ALL: [Self; 4] = [Self::Urgent, Self::High, Self::Medium, Self::Low];

    pub fn from_i64(v: i64) -> Option<Self> {
        usize::try_from(v)
            .ok()
            .and_then(|i| Self::ALL.get(i).copied())
    }

    /// Returns the compact display label used in CLI output (e.g. "P0", "P1").
    pub fn label(self) -> &'static str {
        ["P0", "P1", "P2", "P3"][self as usize]
    }
}

impl ToSql for Priority {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok((*self as i64).into())
    }
}

impl FromSql for Priority {
    fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
        let n = v.as_i64()?;
        Self::from_i64(n).ok_or(FromSqlError::OutOfRange(n))
    }
}

/// `Task` is the core work unit. Each task belongs to a project and has a
/// unique sequence number within that project, forming a display ID like PEG-14.
#[derive(Debug, Clone, Serialize)]
pub struct Task {
    pub id: String,
    pub project_id: String,
    pub sequence_number: i64,
    pub parent_task_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub acceptance_criteria: Option<String>,
    pub status: TaskStatus,
    pub priority: Priority,
    pub is_milestone: bool,
    pub claimed_by: Option<String>,
    pub lease_id: Option<String>,
    pub lease_expires_at: Option<i64>,
    pub git_branch: Option<String>,
    pub git_worktree: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub completed_at: Option<i64>,
}

impl Task {
    /// Returns the human-readable display ID (e.g. "PEG-14").
    /// Requires the project prefix since `Task` stores only `project_id`.
    pub fn display_id(&self, prefix: &str) -> String {
        format!("{}-{}", prefix, self.sequence_number)
    }

    /// Whether this task, as a prerequisite, no longer holds back its dependents: done, or
    /// canceled unless it is a milestone. See `rules::prerequisites_finished`.
    pub fn is_finished(&self) -> bool {
        match self.status {
            TaskStatus::Done => true,
            TaskStatus::Canceled => !self.is_milestone,
            _ => false,
        }
    }

    /// The status a board shows for this task given its `prerequisites`, answering what
    /// can happen next rather than what is stored. A todo task with an unfinished
    /// prerequisite shows as `Blocked`, and a todo milestone whose prerequisites are all
    /// finished awaits a human sign-off, so it shows as `InReview`. Every other task shows
    /// its stored status, which leaves `Todo` meaning claimable under `rules::CLAIM_RULES`.
    pub fn board_status(&self, prerequisites: &[Task]) -> TaskStatus {
        if self.status != TaskStatus::Todo {
            self.status
        } else if !prerequisites_finished(prerequisites) {
            TaskStatus::Blocked
        } else if self.is_milestone {
            TaskStatus::InReview
        } else {
            TaskStatus::Todo
        }
    }

    /// Returns the lease recorded on this task, or `None` when it has no agent or no
    /// lease ID. A done task keeps the lease that completed it.
    pub fn lease(&self) -> Option<Lease<'_>> {
        Some(Lease {
            task_id: &self.id,
            agent_id: self.claimed_by.as_deref()?,
            lease_id: self.lease_id.as_deref()?,
        })
    }
}

/// `Lease` names one agent's hold on a task: the task, the agent, and the lease ID that
/// `claim` or `claim_next` issued. `renew`, `release`, and `complete` take it whole, so
/// the three IDs cannot be passed in the wrong order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease<'a> {
    pub task_id: &'a str,
    pub agent_id: &'a str,
    pub lease_id: &'a str,
}

/// Fields required to create a new task.
pub struct CreateTask {
    /// Client-generated UUIDv7 that makes retries idempotent. `None` lets the server assign one.
    pub id: Option<String>,
    pub project_id: String,
    pub parent_task_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub acceptance_criteria: Option<String>,
    pub priority: Priority,
    /// Marks a human sign-off checkpoint. Agents never claim a milestone, so tasks that
    /// depend on it wait until a human sets it done.
    pub is_milestone: bool,
}

/// Fields that can be updated on an existing task.
/// `None` values leave the corresponding field unchanged, so `UpdateTask::default()`
/// changes nothing.
#[derive(Default)]
pub struct UpdateTask {
    pub title: Option<String>,
    pub description: Option<Option<String>>,
    pub acceptance_criteria: Option<Option<String>>,
    pub priority: Option<Priority>,
    pub is_milestone: Option<bool>,
    pub status: Option<TaskStatus>,
    pub git_branch: Option<Option<String>>,
    pub git_worktree: Option<Option<String>>,
}

/// Represents a dependency edge: `task_id` depends on `depends_on_id`.
#[derive(Debug, Clone, Serialize)]
pub struct TaskDependency {
    pub id: String,
    pub task_id: String,
    pub depends_on_id: String,
    pub created_at: i64,
}
