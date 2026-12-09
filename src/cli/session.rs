// `session.rs` holds what every command handler shares. `Session` opens the database and
// resolves `--project`, task keys, and `--agent`; `Names` turns database IDs into the
// prefixes and agent names output shows.

use std::collections::HashMap;
use std::path::PathBuf;

use rusqlite::Connection;
use serde::Serialize;

use super::key::TaskKey;
use super::{CliError, GlobalArgs};
use crate::agent::model::{Agent, RegisterAgent};
use crate::agent::repository::AgentRepository;
use crate::db;
use crate::error::{self, Error};
use crate::project::model::Project;
use crate::project::repository::ProjectRepository;
use crate::task::model::{Actor, Task};
use crate::task::repository::TaskRepository;

/// Database path under the home directory when `--db` is unset. One database per user
/// lets a board span every project.
const DEFAULT_DB: &str = ".peg/peg.db";

/// `Session` is one command's global options, open database, and the actor its changes
/// are credited to: the `--agent`, or else the user logged in to this machine.
pub struct Session<'a> {
    pub global: &'a GlobalArgs,
    pub conn: Connection,
    actor: Actor,
}

impl<'a> Session<'a> {
    /// Opens `--db`, or `DEFAULT_DB` under `HOME` or `USERPROFILE`, recovers expired leases
    /// because no server runs to do it, and registers `--agent` on first use. Fails with
    /// `CliError::NoHome` when neither is set.
    pub fn open(global: &'a GlobalArgs) -> Result<Self, CliError> {
        let path = match &global.db {
            Some(path) => path.clone(),
            None => {
                let home = std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .ok_or(CliError::NoHome)?;
                let path = PathBuf::from(home).join(DEFAULT_DB);
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                path
            }
        };
        let conn = db::open(&path.to_string_lossy())?;
        TaskRepository::new(&conn, Actor::System).recover_expired_leases()?;
        let actor = match global.agent.as_deref() {
            Some(name) => Actor::Agent(agent_named(&conn, name)?.id),
            None => Actor::User(user_name()),
        };
        Ok(Self {
            global,
            conn,
            actor,
        })
    }

    /// Returns a task repository that credits its changes to this session's actor.
    pub fn tasks(&self) -> TaskRepository<'_> {
        TaskRepository::new(&self.conn, self.actor.clone())
    }

    /// Returns the project `--project` names.
    pub fn project(&self) -> Result<Project, CliError> {
        let prefix = self
            .global
            .project
            .as_deref()
            .ok_or(CliError::MissingOption("--project"))?;
        Ok(ProjectRepository::new(&self.conn).find_by_prefix(prefix)?)
    }

    /// Returns the task `key` names, resolving a bare number against `--project`.
    pub fn task(&self, key: &TaskKey) -> Result<Task, CliError> {
        let (prefix, sequence) = key.resolve(self.global.project.as_deref())?;
        Ok(self.tasks().find_by_display_id(&prefix, sequence)?)
    }

    /// Returns the agent `--agent` names, registering it on this machine on first use.
    pub fn agent(&self) -> Result<Agent, CliError> {
        let name = self
            .global
            .agent
            .as_deref()
            .ok_or(CliError::MissingOption("--agent"))?;
        Ok(agent_named(&self.conn, name)?)
    }

    /// Prints `value` as JSON with `--json`, else the compact `text`.
    pub fn emit<T: Serialize>(
        &self,
        value: &T,
        text: impl FnOnce() -> String,
    ) -> Result<(), CliError> {
        if self.global.json {
            println!("{}", serde_json::to_string(value)?);
        } else {
            let text = text();
            if !text.is_empty() {
                println!("{text}");
            }
        }
        Ok(())
    }
}

/// Returns the agent called `name`, registering it on this machine on first use.
fn agent_named(conn: &Connection, name: &str) -> error::Result<Agent> {
    let agents = AgentRepository::new(conn);
    match agents.find_by_name(name) {
        Err(Error::NotFound(_)) => agents.register(RegisterAgent {
            name: name.to_owned(),
            machine: machine_name(),
            token_budget: None,
            execution_limit: None,
            capabilities: Vec::new(),
        }),
        found => found,
    }
}

fn machine_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|var| std::env::var(var).ok())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn user_name() -> String {
    ["USER", "USERNAME"]
        .iter()
        .find_map(|var| std::env::var(var).ok().filter(|name| !name.is_empty()))
        .unwrap_or_else(|| "user".to_owned())
}

/// `Names` maps project and agent IDs to the prefixes and names output shows.
pub struct Names {
    prefixes: HashMap<String, String>,
    agents: HashMap<String, String>,
}

impl Names {
    pub fn load(conn: &Connection) -> error::Result<Self> {
        let prefixes = ProjectRepository::new(conn)
            .list()?
            .into_iter()
            .map(|p| (p.id, p.prefix))
            .collect();
        let agents = AgentRepository::new(conn)
            .list()?
            .into_iter()
            .map(|a| (a.id, a.name))
            .collect();
        Ok(Self { prefixes, agents })
    }

    /// Adds an agent registered after `load`.
    pub fn remember(&mut self, agent: &Agent) {
        self.agents.insert(agent.id.clone(), agent.name.clone());
    }

    /// Returns the display key, such as `PEG-14`.
    pub fn key(&self, task: &Task) -> String {
        task.display_id(&self.prefixes[&task.project_id])
    }

    /// Returns `#14` for a task in `project_id`, else its full key such as `API-3`.
    pub fn short_key(&self, task: &Task, project_id: &str) -> String {
        if task.project_id == project_id {
            format!("#{}", task.sequence_number)
        } else {
            self.key(task)
        }
    }

    /// Returns the name of agent `id`, or `id` when the agent is unknown.
    pub fn agent<'n>(&'n self, id: &'n str) -> &'n str {
        self.agents.get(id).map_or(id, String::as_str)
    }

    /// Returns the name of the agent holding `task`.
    pub fn assignee(&self, task: &Task) -> Option<String> {
        task.claimed_by
            .as_deref()
            .map(|id| self.agent(id).to_owned())
    }
}
