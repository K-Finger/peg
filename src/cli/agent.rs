//! The `agent` module runs worker commands for the local CLI and the remote listener.
//! Both callers receive the same JSON task and lease fields.

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    CliError, GlobalArgs,
    session::{Names, Session, machine_name},
    task::TaskDetail,
};
use crate::{
    db_context::DbContext,
    error::Error,
    task::model::{Actor, Lease, Task, TaskStatus},
};

/// [`AgentCommand`] defines the operations available to a worker.
#[derive(Debug, Subcommand, Serialize, Deserialize)]
pub enum AgentCommand {
    /// Resume a live claim for this agent or start a new assignment.
    #[command(hide = true)]
    Work,
    /// Claims one ready task. Reuse the request ID when retrying the same claim.
    Next {
        /// Unique identifier for this claim attempt. Retries reuse it.
        #[arg(long)]
        request_id: String,
        /// Lease duration in seconds, from 1 through 1800.
        #[arg(long, default_value_t = 900)]
        lease: i64,
    },
    /// Extends the current lease from the server's current time.
    Renew {
        #[command(flatten)]
        claim: Claim,
        /// Lease duration in seconds, from 1 through 1800.
        #[arg(long, default_value_t = 900)]
        lease: i64,
    },
    /// Returns work to ready, or parks it as blocked with a reason.
    Release {
        #[command(flatten)]
        claim: Claim,
        /// Reason to park the task until a human resolves the issue.
        #[arg(long)]
        blocker: Option<String>,
    },
    /// Sends completed work and its evidence to the human reviewer.
    Submit {
        #[command(flatten)]
        claim: Claim,
        #[arg(long)]
        summary: String,
        /// Verification results to include in the submission note.
        #[arg(long)]
        checks: Option<String>,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        worktree: Option<String>,
    },
}

/// [`Claim`] identifies one attempt to work on a task.
#[derive(Debug, Args, Serialize, Deserialize)]
pub struct Claim {
    key: String,
    /// Lease ID returned by the claim this command acts on.
    #[arg(long)]
    lease_id: String,
}

/// Prints the result of a worker command on the local database.
pub fn run(global: &GlobalArgs, cmd: AgentCommand) -> Result<(), CliError> {
    let value = execute(global, cmd, &machine_name())?;
    println!("{value}");
    Ok(())
}

/// Applies one worker request and reads its result in the same transaction.
pub fn execute(global: &GlobalArgs, cmd: AgentCommand, machine: &str) -> Result<Value, CliError> {
    let session = Session::open(global)?;
    let name = global
        .agent
        .as_deref()
        .ok_or(CliError::MissingOption("--agent"))?;
    let agent = session
        .db_context()
        .agent_service()
        .find_or_register(name, machine)?;
    let actor = Actor::Agent(agent.id.clone());
    let db = DbContext::new(&session.conn, &actor);
    let value = db.write(|| {
        let Some(task) = cmd.apply(db, global, &agent.id)? else {
            return Ok(Value::Null);
        };
        let service = db.task_service();
        let names = Names::load(db)?;
        let id = task.id.clone();
        let lease_id = task.lease_id.clone();
        let detail = TaskDetail::load(&names, &service, service.context(task)?)?;
        Ok(json!({"task": detail, "task_id": id, "lease_id": lease_id, "server_time": db.clock.now()}))
    })?;
    Ok(value)
}

impl Claim {
    /// Resolves the display key and passes the caller's lease ID to the repository.
    fn with_lease(
        self,
        db: DbContext,
        global: &GlobalArgs,
        agent_id: &str,
        apply: impl FnOnce(Lease<'_>) -> crate::error::Result<Task>,
    ) -> crate::error::Result<Task> {
        let key: super::key::TaskKey = self
            .key
            .parse()
            .map_err(|e: String| Error::InvalidInput(e.into()))?;
        let (prefix, sequence) = key.resolve(global.project.as_ref())?;
        let task = db.tasks().find_by_display_id(prefix.as_str(), sequence)?;
        apply(Lease {
            task_id: &task.id,
            agent_id,
            lease_id: &self.lease_id,
        })
    }
}

impl AgentCommand {
    /// Applies the worker's requested transition under the caller's write transaction.
    fn apply(
        self,
        db: DbContext,
        global: &GlobalArgs,
        agent_id: &str,
    ) -> crate::error::Result<Option<Task>> {
        let tasks = db.tasks();
        let task = match self {
            AgentCommand::Work => {
                let prefix = global.project.as_ref().ok_or_else(|| {
                    Error::InvalidInput("run peg init in the repository first".into())
                })?;
                let project = db.projects().find_by_prefix(prefix.as_str())?;
                let Some(task) = tasks.resume_or_claim(&project.id, agent_id, 900)? else {
                    return Ok(None);
                };
                task
            }
            AgentCommand::Next { request_id, lease } => {
                let prefix = global
                    .project
                    .as_ref()
                    .ok_or_else(|| Error::InvalidInput("--project is required".into()))?;
                let project = db.projects().find_by_prefix(prefix.as_str())?;
                let Some(task) = tasks.claim_next(&project.id, agent_id, &request_id, lease)?
                else {
                    return Ok(None);
                };
                task
            }
            AgentCommand::Renew { claim, lease } => {
                claim.with_lease(db, global, agent_id, |held| tasks.renew(held, lease))?
            }
            AgentCommand::Release { claim, blocker } => {
                claim.with_lease(db, global, agent_id, |held| match blocker {
                    Some(reason) => tasks.handoff(held, &reason, TaskStatus::Blocked, None, None),
                    None => tasks.release(held),
                })?
            }
            AgentCommand::Submit {
                claim,
                summary,
                checks,
                branch,
                worktree,
            } => {
                crate::validate::non_blank("summary", &summary)?;
                let mut body = summary;
                if let Some(checks) = checks {
                    body.push_str(&format!("\nChecks: {checks}"));
                }
                claim.with_lease(db, global, agent_id, |held| {
                    tasks.handoff(held, &body, TaskStatus::InReview, branch, worktree)
                })?
            }
        };
        Ok(Some(task))
    }
}
