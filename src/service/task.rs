//! [`TaskService`] creates tasks with prerequisites, resolves their board status, and checks
//! ownership when a caller finishes work. The CLI and board use [`TaskContext`] to display
//! dependencies.

use crate::db_context::DbContext;
use crate::editor::TaskText;
use crate::error::{Detail, Error, Result};
use crate::task::model::{BoardStatus, CreateTask, Task, TaskStatus, UpdateTask};

/// [`TaskContext`] is a task with its dependency edges and the status users see.
pub struct TaskContext {
    pub task: Task,
    /// [`Task::board_status`] computed from `prerequisites`.
    pub status: BoardStatus,
    /// Tasks this one waits for, by priority then creation time.
    pub prerequisites: Vec<Task>,
    /// Tasks that wait for this one, by priority then creation time.
    pub dependents: Vec<Task>,
}

/// [`TaskService`] runs task use cases on a [`DbContext`].
pub struct TaskService<'a> {
    db: DbContext<'a>,
}

impl<'a> TaskService<'a> {
    /// Reads submission notes and human feedback in posting order.
    pub fn notes(&self, task_id: &str) -> Result<Vec<crate::task::review::Note>> {
        self.db.tasks().notes(task_id)
    }

    /// Creates a task service using the supplied context for reads and transactions.
    pub fn new(db: DbContext<'a>) -> Self {
        Self { db }
    }

    /// Creates a task that depends on each of `prerequisite_ids`
    pub fn create(&self, input: CreateTask, prerequisite_ids: &[&str]) -> Result<Task> {
        let tasks = self.db.tasks();

        // A rejected prerequisite rolls back the task and its sequence number.
        self.db.write(|| {
            let task = tasks.create(input)?;
            for prerequisite in prerequisite_ids {
                tasks.add_dependency(&task.id, prerequisite)?;
            }
            Ok(task)
        })
    }

    /// Replaces the text of `task_id` with `edited`, changing only the fields that differ.
    /// The task is read and written in one transaction. Fails with `Conflict` when its text
    /// no longer matches `started`, the text the edit began from, so an edit never silently
    /// overwrites someone else's.
    pub fn replace_text(
        &self,
        task_id: &str,
        started: &TaskText,
        edited: &TaskText,
    ) -> Result<Task> {
        let tasks = self.db.tasks();
        self.db.write(|| {
            let task = tasks.find_by_id(task_id)?;
            let current = TaskText::of(&task);
            if current != *started {
                return Err(Error::Conflict(Detail::task(
                    task_id,
                    "changed while you were editing",
                )));
            }
            let changed = |before: &Option<String>, after: &Option<String>| {
                (before != after).then(|| after.clone())
            };
            let update = UpdateTask {
                title: (current.title != edited.title).then(|| edited.title.clone()),
                description: changed(&current.description, &edited.description),
                acceptance_criteria: changed(
                    &current.acceptance_criteria,
                    &edited.acceptance_criteria,
                ),
                ..Default::default()
            };
            tasks.update(task_id, update)
        })
    }

    /// Creates a task without prerequisites for TUI task creation.
    pub fn create_in(&self, input: CreateTask, status: TaskStatus) -> Result<Task> {
        self.db.write(|| {
            let task = self.create(input, &[])?;
            if task.status == status {
                return Ok(task);
            }
            self.db.tasks().update(&task.id, with_status(status))
        })
    }

    /// Marks `task_id` done on behalf of `actor`, an agent ID or `None` for a human. Only the
    /// agent holding an active task may finish it, by completing its lease. Any other task is
    /// set done directly, which is how a human closes work or signs off a milestone. The task
    /// is read and written in one transaction, so a claim in between cannot be overwritten.
    /// Fails with `HeldBy` when another agent holds the task, and as the repository call does.
    pub fn finish(&self, task_id: &str, actor: Option<&str>) -> Result<Task> {
        let tasks = self.db.tasks();
        self.db.write(|| {
            let task = tasks.find_by_id(task_id)?;
            if task.status != TaskStatus::Active {
                return tasks.update(task_id, with_status(TaskStatus::Done));
            }
            match task.lease() {
                // A human took the task, so there is no lease to complete.
                None => tasks.update(task_id, with_status(TaskStatus::Done)),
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
        self.db
            .snapshot(|| self.contexts(self.db.tasks().list_by_project(project_id)?))
    }

    /// Returns the status users see for each of `tasks`, in order, loading every task's
    /// prerequisites in one query.
    pub fn board_statuses(&self, tasks: &[Task]) -> Result<Vec<BoardStatus>> {
        let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
        let prerequisites = self.db.tasks().prerequisites_of(&ids)?;
        Ok(tasks
            .iter()
            .map(|t| t.board_status(prerequisites.get(&t.id).map_or(&[], Vec::as_slice)))
            .collect())
    }

    /// Returns each task's context, in order, with two queries for all of their edges.
    fn contexts(&self, tasks: Vec<Task>) -> Result<Vec<TaskContext>> {
        let repo = self.db.tasks();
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

/// Returns an [`UpdateTask`] that only changes the status.
fn with_status(status: TaskStatus) -> UpdateTask {
    UpdateTask {
        status: Some(status),
        ..Default::default()
    }
}
