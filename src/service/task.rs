// `task.rs` defines `TaskService`, the task use cases the CLI and board call: creating a task
// with its prerequisites, loading tasks with their dependency edges and board status, and
// passing single-repository operations through to `TaskRepository`.

use rusqlite::Connection;

use crate::db;
use crate::error::Result;
use crate::task::model::{CreateTask, Lease, Task, TaskDependency, TaskStatus, UpdateTask};
use crate::task::repository::TaskRepository;
use crate::time::{self, Clock};

/// `TaskContext` is a task with its dependency edges and the status users see.
pub struct TaskContext {
    pub task: Task,
    /// `Task::board_status` computed from `prerequisites`.
    pub status: TaskStatus,
    /// Tasks this one waits for, by priority then creation time.
    pub prerequisites: Vec<Task>,
    /// Tasks that wait for this one, by priority then creation time.
    pub dependents: Vec<Task>,
}

/// `TaskService` runs task use cases on top of `TaskRepository`.
pub struct TaskService<'a> {
    conn: &'a Connection,
    tasks: TaskRepository<'a>,
}

impl<'a> TaskService<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self::with_clock(conn, &time::SYSTEM)
    }

    pub fn with_clock(conn: &'a Connection, clock: &'a dyn Clock) -> Self {
        Self {
            conn,
            tasks: TaskRepository::with_clock(conn, clock),
        }
    }

    /// Creates a task that depends on each of `prerequisite_ids`, in one transaction so a
    /// failed edge leaves no task behind and the project's numbering gapless. Fails as
    /// `TaskRepository::create` and `TaskRepository::add_dependency` do.
    pub fn create(&self, input: CreateTask, prerequisite_ids: &[&str]) -> Result<Task> {
        db::immediate(self.conn, || {
            let task = self.tasks.create(input)?;
            for prerequisite in prerequisite_ids {
                self.tasks.add_dependency(&task.id, prerequisite)?;
            }
            Ok(task)
        })
    }

    /// Loads `task`'s prerequisites and dependents and computes its board status.
    pub fn context(&self, task: Task) -> Result<TaskContext> {
        let prerequisites = self.tasks.list_dependencies(&task.id)?;
        let dependents = self.tasks.list_dependents(&task.id)?;
        Ok(TaskContext {
            status: task.board_status(&prerequisites),
            task,
            prerequisites,
            dependents,
        })
    }

    /// Returns the context of every task in a project, in `list_by_project` order.
    pub fn project_contexts(&self, project_id: &str) -> Result<Vec<TaskContext>> {
        self.tasks
            .list_by_project(project_id)?
            .into_iter()
            .map(|task| self.context(task))
            .collect()
    }

    /// Returns the status users see for `task`, loading its prerequisites.
    pub fn board_status(&self, task: &Task) -> Result<TaskStatus> {
        Ok(task.board_status(&self.tasks.list_dependencies(&task.id)?))
    }

    /// See `TaskRepository::find_by_display_id`.
    pub fn find_by_display_id(&self, prefix: &str, sequence: i64) -> Result<Task> {
        self.tasks.find_by_display_id(prefix, sequence)
    }

    /// See `TaskRepository::list_by_project`.
    pub fn list_by_project(&self, project_id: &str) -> Result<Vec<Task>> {
        self.tasks.list_by_project(project_id)
    }

    /// See `TaskRepository::list_ready`.
    pub fn list_ready(&self, project_id: &str, limit: u32) -> Result<Vec<Task>> {
        self.tasks.list_ready(project_id, limit)
    }

    /// See `TaskRepository::add_dependency`.
    pub fn add_dependency(&self, task_id: &str, depends_on_id: &str) -> Result<TaskDependency> {
        self.tasks.add_dependency(task_id, depends_on_id)
    }

    /// See `TaskRepository::remove_dependency`.
    pub fn remove_dependency(&self, task_id: &str, depends_on_id: &str) -> Result<bool> {
        self.tasks.remove_dependency(task_id, depends_on_id)
    }

    /// See `TaskRepository::claim`.
    pub fn claim(&self, task_id: &str, agent_id: &str, lease_duration_secs: i64) -> Result<Task> {
        self.tasks.claim(task_id, agent_id, lease_duration_secs)
    }

    /// See `TaskRepository::complete`.
    pub fn complete(&self, lease: Lease<'_>) -> Result<Task> {
        self.tasks.complete(lease)
    }

    /// See `TaskRepository::update`.
    pub fn update(&self, id: &str, input: UpdateTask) -> Result<Task> {
        self.tasks.update(id, input)
    }

    /// See `TaskRepository::delete`.
    pub fn delete(&self, id: &str) -> Result<bool> {
        self.tasks.delete(id)
    }

    /// See `TaskRepository::recover_expired_leases`.
    pub fn recover_expired_leases(&self) -> Result<u64> {
        self.tasks.recover_expired_leases()
    }
}
