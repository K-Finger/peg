// `history.rs` adds activity history to `TaskRepository`. Every task write calls `record` inside
// its own write transaction, so an event commits or rolls back with the change it describes.
// `history` reads one task's events back.
//
// Each event type's `detail` fields:
//   task_created        title, priority, is_milestone
//   task_updated        {field: {from, to}} per changed title, description,
//                       acceptance_criteria, is_milestone, git_branch, git_worktree
//   status_changed      from, to (stored status strings)
//   priority_changed    from, to (stored priority integers)
//   task_completed      from (by `update`), or lease_id (by `complete`)
//   task_claimed        lease_id, expires_at
//   task_released       lease_id
//   lease_expired       agent_id, lease_id, expires_at
//   dependency_added    depends_on (task ID)
//   dependency_removed  depends_on (task ID)
//   task_deleted        task_id, sequence_number, title

use rusqlite::params;
use serde_json::{Map, Value, json};

use crate::db::{self, impl_from_row};
use crate::error::Result;

use super::model::{Actor, EventType, Task, TaskEvent, TaskStatus};
use super::repository::TaskRepository;

impl_from_row!(TaskEvent {
    id,
    project_id,
    task_id,
    agent_id,
    actor,
    event_type,
    detail,
    created_at,
});

/// The `actor` stored for `Actor::System`.
pub(super) const SYSTEM_ACTOR: &str = "system";

impl TaskRepository<'_> {
    /// Returns the latest `limit` events of `task_id`, oldest first. Fails with `NotFound`
    /// for a missing task.
    pub fn history(&self, task_id: &str, limit: u32) -> Result<Vec<TaskEvent>> {
        self.find_by_id(task_id)?;
        let mut events: Vec<TaskEvent> = db::query_all(
            self.conn,
            "SELECT * FROM events WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2",
            params![task_id, limit],
        )?;
        events.reverse();
        Ok(events)
    }

    /// Appends an event about `task` by `actor`. Callers run it in the write transaction of
    /// the change it records.
    pub(super) fn record(
        &self,
        actor: &Actor,
        task: &Task,
        event_type: EventType,
        detail: Value,
    ) -> Result<()> {
        self.record_in(actor, &task.project_id, Some(&task.id), event_type, detail)
    }

    /// Appends an event to `project_id`'s log, about `task_id` when it is `Some`. An agent
    /// actor's name is copied in so the event still names it after the agent is deleted.
    pub(super) fn record_in(
        &self,
        actor: &Actor,
        project_id: &str,
        task_id: Option<&str>,
        event_type: EventType,
        detail: Value,
    ) -> Result<()> {
        let (agent_id, name) = match actor {
            Actor::Agent(id) => (Some(id.as_str()), None),
            Actor::User(name) => (None, Some(name.as_str())),
            Actor::System => (None, Some(SYSTEM_ACTOR)),
        };
        db::execute(
            self.conn,
            "INSERT INTO events (project_id, task_id, agent_id, actor, event_type, detail, created_at)
             VALUES (?1, ?2, ?3, COALESCE(?4, (SELECT name FROM agents WHERE id = ?3), ?3), ?5, ?6, ?7)",
            params![
                project_id,
                task_id,
                agent_id,
                name,
                event_type,
                detail,
                self.clock.now()
            ],
        )?;
        Ok(())
    }

    /// Records what an `update` changed from `before` to `after`: one `task_updated` event for
    /// the edited fields, then `priority_changed`, then `status_changed`, or `task_completed`
    /// when the task became done. Records nothing when no field changed.
    pub(super) fn record_update(&self, before: &Task, after: &Task) -> Result<()> {
        let mut fields = Map::new();
        let mut diff = |name: &str, from: Value, to: Value| {
            if from != to {
                fields.insert(name.into(), json!({ "from": from, "to": to }));
            }
        };
        diff("title", json!(before.title), json!(after.title));
        diff(
            "description",
            json!(before.description),
            json!(after.description),
        );
        diff(
            "acceptance_criteria",
            json!(before.acceptance_criteria),
            json!(after.acceptance_criteria),
        );
        diff(
            "is_milestone",
            json!(before.is_milestone),
            json!(after.is_milestone),
        );
        diff(
            "git_branch",
            json!(before.git_branch),
            json!(after.git_branch),
        );
        diff(
            "git_worktree",
            json!(before.git_worktree),
            json!(after.git_worktree),
        );
        if !fields.is_empty() {
            self.record(
                &self.actor,
                after,
                EventType::TaskUpdated,
                Value::Object(fields),
            )?;
        }
        if before.priority != after.priority {
            let detail = json!({ "from": before.priority as i64, "to": after.priority as i64 });
            self.record(&self.actor, after, EventType::PriorityChanged, detail)?;
        }
        if before.status != after.status {
            let (event_type, detail) = if after.status == TaskStatus::Done {
                (EventType::TaskCompleted, json!({ "from": before.status }))
            } else {
                let detail = json!({ "from": before.status, "to": after.status });
                (EventType::StatusChanged, detail)
            };
            self.record(&self.actor, after, event_type, detail)?;
        }
        Ok(())
    }
}
