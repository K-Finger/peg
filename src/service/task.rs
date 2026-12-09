// `task.rs` defines `TaskService`, the task use cases that compose several writes or depend
// on who is acting: creating a task with its prerequisites, changing a status on behalf of
// an agent or a human, and loading tasks with their dependency edges and board status.
// Single-repository operations are called on `Store::tasks` directly.

use crate::error::{Error, Result};
use crate::store::Store;
use crate::task::model::{CreateTask, Task, TaskStatus, UpdateTask};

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

/// `TaskService` runs task use cases on a `Store`.
pub struct TaskService<'a> {
    store: Store<'a>,
}

impl<'a> TaskService<'a> {
    pub fn new(store: Store<'a>) -> Self {
        Self { store }
    }

    /// Creates a task that depends on each of `prerequisite_ids`, in one transaction so a
    /// failed edge leaves no task behind and the project's numbering gapless. Fails as
    /// `TaskRepository::create` and `TaskRepository::add_dependency` do.
    pub fn create(&self, input: CreateTask, prerequisite_ids: &[&str]) -> Result<Task> {
        let tasks = self.store.tasks();
        self.store.write(|| {
            let task = tasks.create(input)?;
            for prerequisite in prerequisite_ids {
                tasks.add_dependency(&task.id, prerequisite)?;
            }
            Ok(task)
        })
    }

    /// Marks `task_id` done on behalf of `actor`, an agent ID or `None` for a human. Only the
    /// agent holding an active task may finish it, by completing its lease. Any other task is
    /// set done directly, which is how a human closes work or signs off a milestone. The task
    /// is read and written in one transaction, so a claim in between cannot be overwritten.
    /// Fails with `HeldBy` when another agent holds the task, and as the repository call does.
    pub fn finish(&self, task_id: &str, actor: Option<&str>) -> Result<Task> {
        let tasks = self.store.tasks();
        self.store.write(|| {
            let task = tasks.find_by_id(task_id)?;
            if task.status != TaskStatus::Active {
                return tasks.update(task_id, with_status(TaskStatus::Done));
            }
            match task.lease() {
                Some(lease) if Some(lease.agent_id) == actor => tasks.complete(lease),
                _ => Err(Error::HeldBy {
                    task_id: task.id.clone(),
                    agent_id: task.claimed_by.clone().unwrap_or_default(),
                }),
            }
        })
    }

    /// Loads `task`'s prerequisites and dependents and computes its board status.
    pub fn context(&self, task: Task) -> Result<TaskContext> {
        let tasks = self.store.tasks();
        let prerequisites = tasks.list_dependencies(&task.id)?;
        let dependents = tasks.list_dependents(&task.id)?;
        Ok(TaskContext {
            status: task.board_status(&prerequisites),
            task,
            prerequisites,
            dependents,
        })
    }

    /// Returns the context of every task in a project, in `list_by_project` order, all read
    /// from one snapshot so a concurrent write never shows half applied.
    pub fn project_contexts(&self, project_id: &str) -> Result<Vec<TaskContext>> {
        self.store.snapshot(|| {
            self.store
                .tasks()
                .list_by_project(project_id)?
                .into_iter()
                .map(|task| self.context(task))
                .collect()
        })
    }

    /// Returns the status users see for `task`, loading its prerequisites.
    pub fn board_status(&self, task: &Task) -> Result<TaskStatus> {
        Ok(task.board_status(&self.store.tasks().list_dependencies(&task.id)?))
    }
}

/// Returns an `UpdateTask` that only changes the status.
fn with_status(status: TaskStatus) -> UpdateTask {
    UpdateTask {
        status: Some(status),
        ..Default::default()
    }
}
