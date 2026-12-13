//! `model.rs` defines the task domain types: [`Task`], [`TaskStatus`], [`Priority`], [`Lease`], the
//! [`CreateTask`] and [`UpdateTask`] inputs, and the activity history types [`TaskEvent`],
//! [`EventType`], and [`Actor`]. `TaskRepository` in `repository.rs` persists them.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::Serialize;

use super::rules::prerequisites_finished;
use crate::db::sql_enum;

sql_enum! {
    /// [`TaskStatus`] lists the stored lifecycle states. An agent enters `Active` by `claim`,
    /// under a lease; a human enters it by setting the status, with no lease. Leaving `Active`
    /// ends any lease. Users see [`BoardStatus`] instead.
    pub enum TaskStatus {
        Backlog => "backlog",
        Ready => "ready",
        Active => "active",
        InReview => "in_review",
        Blocked => "blocked",
        Done => "done",
        Canceled => "canceled",
    }
}

impl TaskStatus {
    /// Returns whether the task is done or canceled. Unlike [`Task::is_finished`], a canceled
    /// milestone counts.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Canceled)
    }

    /// Returns whether someone is working on the task: active or in review.
    pub fn is_in_progress(self) -> bool {
        matches!(self, Self::Active | Self::InReview)
    }

    /// Returns whether work on the task has begun: in progress or done.
    pub fn is_started(self) -> bool {
        self.is_in_progress() || self == Self::Done
    }

    /// Returns whether a task entering this status keeps the agent that held it, as a record
    /// of who did the work. Other statuses unassign it.
    fn keeps_assignee(self) -> bool {
        matches!(self, Self::InReview | Self::Done)
    }
}

/// [`BoardStatus`] is the status users see, which [`Task::board_status`] derives from the stored
/// [`TaskStatus`] and the task's prerequisites. A stored-ready task waiting on prerequisites
/// shows `Blocked`, and a milestone ready for sign-off shows `InReview`, so `Ready` always
/// means an agent can claim it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardStatus {
    Backlog,
    Ready,
    Active,
    InReview,
    Blocked,
    Done,
    Canceled,
}

impl BoardStatus {
    pub fn as_str(self) -> &'static str {
        TaskStatus::from(self).as_str()
    }

    /// Returns whether the task is done or canceled.
    pub fn is_closed(self) -> bool {
        TaskStatus::from(self).is_closed()
    }
}

impl From<TaskStatus> for BoardStatus {
    fn from(status: TaskStatus) -> Self {
        match status {
            TaskStatus::Backlog => Self::Backlog,
            TaskStatus::Ready => Self::Ready,
            TaskStatus::Active => Self::Active,
            TaskStatus::InReview => Self::InReview,
            TaskStatus::Blocked => Self::Blocked,
            TaskStatus::Done => Self::Done,
            TaskStatus::Canceled => Self::Canceled,
        }
    }
}

impl From<BoardStatus> for TaskStatus {
    fn from(status: BoardStatus) -> Self {
        match status {
            BoardStatus::Backlog => Self::Backlog,
            BoardStatus::Ready => Self::Ready,
            BoardStatus::Active => Self::Active,
            BoardStatus::InReview => Self::InReview,
            BoardStatus::Blocked => Self::Blocked,
            BoardStatus::Done => Self::Done,
            BoardStatus::Canceled => Self::Canceled,
        }
    }
}

/// [`LeaseState`] classifies a task against a lease presented by an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseState {
    /// The lease holds the active task and has not expired.
    Live,
    /// The lease holds the active task but expired, and recovery has not reclaimed it.
    Expired,
    /// The lease completed the task.
    CompletedByThis,
    /// Another lease or agent holds the active task.
    HeldByOther,
    /// No lease holds the task, and this one did not complete it.
    Ended,
}

/// [`Priority`] ranks tasks. Lower values are higher priority.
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

    /// Maps a stored rank from zero through three to a priority.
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

/// [`Task`] is the core work unit. It belongs to a project, and its per-project sequence number
/// forms a display ID like PEG-14.
#[derive(Debug, Clone, Serialize)]
pub struct Task {
    pub id: String,
    pub project_id: String,
    /// Project-local number used in the display key.
    pub sequence_number: i64,
    /// Parent task in the same project, if this is a subtask.
    pub parent_task_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub acceptance_criteria: Option<String>,
    pub status: TaskStatus,
    pub priority: Priority,
    pub is_milestone: bool,
    /// Agent ID retained on reviewed or completed work for attribution.
    pub claimed_by: Option<String>,
    pub lease_id: Option<String>,
    /// Unix timestamp in seconds when the active lease stops accepting work.
    pub lease_expires_at: Option<i64>,
    pub git_branch: Option<String>,
    pub git_worktree: Option<String>,
    /// Unix timestamp of creation, in seconds.
    pub created_at: i64,
    /// Unix timestamp of the most recent change, in seconds.
    pub updated_at: i64,
    /// Unix timestamp of completion, in seconds, while the task is done.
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
    pub fn board_status(&self, prerequisites: &[Task]) -> BoardStatus {
        if self.status != TaskStatus::Ready {
            self.status.into()
        } else if !prerequisites_finished(prerequisites) {
            BoardStatus::Blocked
        } else if self.is_milestone {
            BoardStatus::InReview
        } else {
            BoardStatus::Ready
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

    /// Classifies this task against `lease` at time `now`. A lease expires at
    /// `lease_expires_at`, the instant recovery may reclaim it.
    pub fn lease_state(&self, lease: Lease<'_>, now: i64) -> LeaseState {
        let ours = self.lease().is_some_and(|held| held == lease);
        match (self.status, ours) {
            (TaskStatus::Active, true) if self.lease_expires_at > Some(now) => LeaseState::Live,
            (TaskStatus::Active, true) => LeaseState::Expired,
            (TaskStatus::Active, false) => LeaseState::HeldByOther,
            (TaskStatus::Done, true) => LeaseState::CompletedByThis,
            _ => LeaseState::Ended,
        }
    }

    /// Returns this task with `input` applied at `now`, as `update` would store it. Changing
    /// the status ends any lease, unassigns the agent unless `keeps_assignee`, and sets
    /// `completed_at` exactly while the task is done. `UPDATE_RULES` judge the result.
    pub fn apply(&self, input: UpdateTask, now: i64) -> Task {
        let mut next = self.clone();
        set(&mut next.title, input.title);
        set(&mut next.description, input.description);
        set(&mut next.acceptance_criteria, input.acceptance_criteria);
        set(&mut next.priority, input.priority);
        set(&mut next.is_milestone, input.is_milestone);
        set(&mut next.git_branch, input.git_branch);
        set(&mut next.git_worktree, input.git_worktree);
        set(&mut next.status, input.status);
        if next.status != self.status {
            next.lease_id = None;
            next.lease_expires_at = None;
            if !next.status.keeps_assignee() {
                next.claimed_by = None;
            }
            next.completed_at = (next.status == TaskStatus::Done).then_some(now);
        }
        next.updated_at = now;
        next
    }
}

/// Replaces `field` with `value` when the patch sets it.
fn set<T>(field: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *field = value;
    }
}

/// [`Lease`] identifies an agent's hold on a task by the task, agent, and lease ID from `claim`
/// or `claim_next`. `renew`, `release`, and `complete` take it whole so the IDs cannot be swapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease<'a> {
    pub task_id: &'a str,
    pub agent_id: &'a str,
    pub lease_id: &'a str,
}

/// [`CreateTask`] holds the fields for a new task.
pub struct CreateTask {
    /// Client-generated UUIDv7 that makes retries idempotent. `None` lets the server assign one.
    pub id: Option<String>,
    pub project_id: String,
    /// Parent task in the same project, if this is a subtask.
    pub parent_task_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub acceptance_criteria: Option<String>,
    pub priority: Priority,
    /// Marks a human sign-off checkpoint. Agents never claim a milestone, so tasks that
    /// depend on it wait until a human sets it done.
    pub is_milestone: bool,
}

/// [`UpdateTask`] lists the task fields to change. `None` keeps a field, so
/// `UpdateTask::default()` changes nothing.
#[derive(Default, Clone)]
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

/// [`TaskDependency`] is an edge recording that `task_id` depends on `depends_on_id`.
#[derive(Debug, Clone, Serialize)]
pub struct TaskDependency {
    pub id: String,
    pub task_id: String,
    /// ID of the prerequisite that the waiting task depends on.
    pub depends_on_id: String,
    /// Unix timestamp of creation, in seconds.
    pub created_at: i64,
}

sql_enum! {
    /// [`EventType`] identifies the recorded change in the SQLite event log.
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

/// [`Actor`] is who makes a change, recorded on every event it causes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    /// A registered agent, by ID. Events store its name as of the change.
    Agent(String),
    /// A human, or an agent not yet registered, by name.
    User(String),
    /// peg itself, such as lease recovery.
    System,
}

/// [`TaskEvent`] records a committed change and the actor responsible for it.
///
/// The event type determines which fields appear in `detail`.
///
/// ```text
/// task_created        title, priority, is_milestone
/// task_updated        {field: {from, to}} per changed title, description,
///                     acceptance_criteria, is_milestone, git_branch, git_worktree
/// status_changed      from, to (stored status strings)
/// priority_changed    from, to (stored priority integers)
/// task_completed      from (by `update`), or lease_id (by `complete`)
/// task_claimed        lease_id, expires_at
/// task_released       lease_id
/// lease_expired       agent_id, lease_id, expires_at
/// dependency_added    depends_on (task ID)
/// dependency_removed  depends_on (task ID)
/// task_deleted        task_id, sequence_number, title
/// comment_added       comment_id
/// ```
#[derive(Debug, Clone, Serialize)]
pub struct TaskEvent {
    pub id: i64,
    pub project_id: String,
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub actor: String,
    pub event_type: EventType,
    pub detail: Option<serde_json::Value>,
    /// Unix timestamp of creation, in seconds.
    pub created_at: i64,
}
