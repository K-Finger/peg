//! This module extends [`TaskRepository`] with worker handoffs and human reviews.
//! The task CLI reads the resulting notes through [`TaskRepository::notes`].

use crate::db::{self, impl_from_row};
use crate::error::{Error, Result};
use crate::validate;
use rusqlite::params;
use serde::Serialize;
use serde_json::json;

use super::model::{Actor, EventType, Lease, LeaseState, Task, TaskStatus, UpdateTask};
use super::repository::TaskRepository;

/// [`Note`] holds a message for the reviewer or the next worker.
#[derive(Serialize)]
pub struct Note {
    /// Worker or user name recorded when the note was posted.
    pub author: String,
    pub body: String,
    /// Unix timestamp of the note, in seconds.
    pub created_at: i64,
}

impl_from_row!(Note {
    author,
    body,
    created_at
});

impl TaskRepository<'_> {
    /// Reads handoffs and reviewer feedback in posting order.
    pub fn notes(&self, id: &str) -> Result<Vec<Note>> {
        db::query_all(
            self.conn,
            "SELECT author, body, created_at FROM comments WHERE task_id = ?1 ORDER BY created_at, rowid",
            [id],
        )
    }

    /// Records the note and its author in task history.
    fn note(&self, task: &Task, body: &str) -> Result<()> {
        validate::non_blank("note", body)?;
        let author = match self.actor {
            Actor::User(name) => name.clone(),
            Actor::System => "system".into(),
            Actor::Agent(id) => {
                self.conn
                    .query_row("SELECT name FROM agents WHERE id = ?1", [id], |r| r.get(0))?
            }
        };
        let id = db::new_id();
        db::execute(
            self.conn,
            "INSERT INTO comments (id,task_id,author,body,created_at) VALUES (?1,?2,?3,?4,?5)",
            params![id, task.id, author, body, self.clock.now()],
        )?;
        self.record(
            self.actor,
            task,
            EventType::CommentAdded,
            json!({"comment_id":id}),
        )
    }

    /// Submits a result for review, or parks the task when the worker reports a blocker.
    /// Checking the lease inside the transaction prevents a previous holder overwriting later work.
    pub fn handoff(
        &self,
        lease: Lease<'_>,
        body: &str,
        status: TaskStatus,
        branch: Option<String>,
        worktree: Option<String>,
    ) -> Result<Task> {
        db::immediate(self.conn, || {
            if !matches!(status, TaskStatus::Blocked | TaskStatus::InReview) {
                return Err(Error::InvalidInput(
                    "handoff requires blocked or in_review".into(),
                ));
            }
            let task = self.find_by_id(lease.task_id)?;
            if task.lease_state(lease, self.clock.now()) != LeaseState::Live {
                return Err(Error::Conflict(
                    "handoff requires the current live lease".into(),
                ));
            }
            self.note(&task, body)?;
            self.update(
                &task.id,
                UpdateTask {
                    status: Some(status),
                    git_branch: branch.map(Some),
                    git_worktree: worktree.map(Some),
                    ..Default::default()
                },
            )
        })
    }

    /// Approves a submission or returns it to the queue with the reviewer's feedback.
    pub fn review(&self, id: &str, feedback: Option<&str>) -> Result<Task> {
        db::immediate(self.conn, || {
            let task = self.find_by_id(id)?;
            if task.status != TaskStatus::InReview {
                return Err(Error::Conflict(
                    "only submitted work can be reviewed".into(),
                ));
            }
            let status = if let Some(body) = feedback {
                self.note(&task, body)?;
                TaskStatus::Ready
            } else {
                TaskStatus::Done
            };
            self.update(
                id,
                UpdateTask {
                    status: Some(status),
                    ..Default::default()
                },
            )
        })
    }
}
