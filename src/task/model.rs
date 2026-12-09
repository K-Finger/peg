// `model.rs` defines the task domain types: `Task`, `TaskStatus`, `Priority`, `Lease`, the
// `CreateTask` and `UpdateTask` inputs, and the activity history types `TaskEvent`,
// `EventType`, and `Actor`. `TaskRepository` in `repository.rs` persists them.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::Serialize;

use super::rules::prerequisites_finished;
use crate::db::sql_enum;

sql_enum! {
    /// `TaskStatus` lists the stored lifecycle states. Only `claim` enters `Active`, and
    /// leaving `Active` ends the lease. Users see `Task::board_status` instead.
    pub enum TaskStatus {
        Ready => "ready",
        Active => "active",
        InReview => "in_review",
        Blocked => "blocked",
        Done => "done",
        Canceled => "canceled",
    }
}

impl TaskStatus {
    /// Returns whether the task is done or canceled. Unlike `Task::is_finished`, a canceled
    /// milestone counts.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Canceled)
    }
}

/// `Priority` ranks tasks. Lower values are higher priority.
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

    /// Returns the CLI display label, such as "P0".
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

/// `Task` is the core work unit. It belongs to a project, and its per-project sequence number
/// forms a display ID like PEG-14.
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
    /// Returns the display ID, such as "PEG-14", for the project's `prefix`.
    pub fn display_id(&self, prefix: &str) -> String {
        format!("{}-{}", prefix, self.sequence_number)
    }

    /// Returns whether this task no longer blocks its dependents: done, or canceled and not
    /// a milestone.
    pub fn is_finished(&self) -> bool {
        match self.status {
            TaskStatus::Done => true,
            TaskStatus::Canceled => !self.is_milestone,
            _ => false,
        }
    }

    /// Returns the status users see. An unstarted task waiting on `prerequisites` shows
    /// `Blocked` and an unstarted milestone ready for sign-off shows `InReview`, so `Ready`
    /// always means claimable.
    pub fn board_status(&self, prerequisites: &[Task]) -> TaskStatus {
        if self.status != TaskStatus::Ready {
            self.status
        } else if !prerequisites_finished(prerequisites) {
            TaskStatus::Blocked
        } else if self.is_milestone {
            TaskStatus::InReview
        } else {
            TaskStatus::Ready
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

/// `Lease` identifies an agent's hold on a task by the task, agent, and lease ID from `claim`
/// or `claim_next`. `renew`, `release`, and `complete` take it whole so the IDs cannot be swapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease<'a> {
    pub task_id: &'a str,
    pub agent_id: &'a str,
    pub lease_id: &'a str,
}

/// `CreateTask` holds the fields for a new task.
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

/// `UpdateTask` lists the task fields to change. `None` keeps a field, so
/// `UpdateTask::default()` changes nothing.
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

/// `TaskDependency` is an edge recording that `task_id` depends on `depends_on_id`.
#[derive(Debug, Clone, Serialize)]
pub struct TaskDependency {
    pub id: String,
    pub task_id: String,
    pub depends_on_id: String,
    pub created_at: i64,
}

sql_enum! {
    /// `EventType` names what an event records. `TaskRepository` writes the task events;
    /// the rest are reserved for comments, labels, agents, and projects.
    pub enum EventType {
        TaskCreated => "task_created",
        TaskUpdated => "task_updated",
        TaskDeleted => "task_deleted",
        StatusChanged => "status_changed",
        PriorityChanged => "priority_changed",
        TaskClaimed => "task_claimed",
        TaskReleased => "task_released",
        TaskCompleted => "task_completed",
        LeaseExpired => "lease_expired",
        DependencyAdded => "dependency_added",
        DependencyRemoved => "dependency_removed",
        CommentAdded => "comment_added",
        LabelAdded => "label_added",
        LabelRemoved => "label_removed",
        AgentRegistered => "agent_registered",
        AgentHeartbeat => "agent_heartbeat",
        AgentOffline => "agent_offline",
        ProjectCreated => "project_created",
        ProjectUpdated => "project_updated",
    }
}

/// `Actor` is who makes a change, recorded on every event it causes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    /// A registered agent, by ID. Events store its name as of the change.
    Agent(String),
    /// A human, by user name.
    User(String),
    /// peg itself, such as lease recovery.
    System,
}

/// `TaskEvent` is one row of the `events` audit log. `detail` holds the event-specific
/// fields `TaskRepository` documents for each `EventType`.
#[derive(Debug, Clone, Serialize)]
pub struct TaskEvent {
    pub id: i64,
    pub project_id: String,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub actor: String,
    pub event_type: EventType,
    pub detail: Option<serde_json::Value>,
    pub created_at: i64,
}
