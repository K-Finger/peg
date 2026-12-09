// `task.rs` defines `TaskService`, the task use cases that compose several writes or depend
// on who is acting: creating a task with its prerequisites, changing a status on behalf of
// an agent or a human, and loading tasks with their dependency edges and board status.
// Single-repository operations are called on `Store::tasks` directly.

use crate::error::{Error, Result};
use crate::store::Store;
use crate::task::model::{BoardStatus, CreateTask, Task, TaskStatus, UpdateTask};

/// `TaskContext` is a task with its dependency edges and the status users see.
pub struct TaskContext {
    pub task: Task,
    /// `Task::board_status` computed from `prerequisites`.
    pub status: BoardStatus,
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
        let mut contexts = self.contexts(vec![task])?;
        Ok(contexts.pop().expect("one context per task"))
    }

    /// Returns the context of every task in a project, in `list_by_project` order, all read
    /// from one snapshot so a concurrent write never shows half applied.
    pub fn project_contexts(&self, project_id: &str) -> Result<Vec<TaskContext>> {
        self.store
            .snapshot(|| self.contexts(self.store.tasks().list_by_project(project_id)?))
    }

    /// Returns the status users see for each of `tasks`, in order, loading every task's
    /// prerequisites in one query.
    pub fn board_statuses(&self, tasks: &[Task]) -> Result<Vec<BoardStatus>> {
        let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
        let prerequisites = self.store.tasks().prerequisites_of(&ids)?;
        Ok(tasks
            .iter()
            .map(|t| t.board_status(prerequisites.get(&t.id).map_or(&[], Vec::as_slice)))
            .collect())
    }

    /// Returns each task's context, in order, with two queries for all of their edges.
    fn contexts(&self, tasks: Vec<Task>) -> Result<Vec<TaskContext>> {
        let repo = self.store.tasks();
        let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
        let mut prerequisites = repo.prerequisites_of(&ids)?;
        let mut dependents = repo.dependents_of(&ids)?;
        Ok(tasks
            .into_iter()
            .map(|task| {
                let prerequisites = prerequisites.remove(&task.id).unwrap_or_default();
                TaskContext {
                    status: task.board_status(&prerequisites),
                    dependents: dependents.remove(&task.id).unwrap_or_default(),
                    prerequisites,
                    task,
                }
            })
            .collect())
    }
}

/// Returns an `UpdateTask` that only changes the status.
fn with_status(status: TaskStatus) -> UpdateTask {
    UpdateTask {
        status: Some(status),
        ..Default::default()
    }
}
