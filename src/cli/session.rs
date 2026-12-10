//! [`Session`] opens the command's database and resolves project prefixes, task keys, and agent
//! names. [`Names`] translates stored IDs for CLI output.

use std::collections::HashMap;
use std::path::PathBuf;

use rusqlite::Connection;
use serde::Serialize;

use super::key::TaskKey;
use super::{CliError, GlobalArgs};
use crate::agent::model::Agent;
use crate::db;
use crate::db_context::DbContext;
use crate::error::{self, Error, Subject};
use crate::project::model::Project;
use crate::task::model::{Actor, Task};
use crate::task::repository::TaskRepository;

/// Database path under the home directory when `--db` is unset. One database per user
/// lets a board span every project.
const DEFAULT_DB: &str = ".peg/peg.db";

/// [`Session`] is one command's global options, open database, and the actor task history
/// credits its writes to.
pub struct Session<'a> {
    pub global: &'a GlobalArgs,
    pub conn: Connection,
    actor: Actor,
}

impl<'a> Session<'a> {
    /// Opens the configured database, recovers expired leases, and resolves the actor for history.
    ///
    /// Without an explicit path, the session uses `.peg/peg.db` under `HOME` or `USERPROFILE`.
    /// An unregistered worker name identifies a user until a command registers the agent.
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
        let system = DbContext::new(&conn, &Actor::System);
        system.tasks().recover_expired_leases()?;
        let actor = match global.agent.as_deref() {
            Some(name) => match system.agents().find_by_name(name) {
                Ok(agent) => Actor::Agent(agent.id),
                Err(Error::NotFound(_)) => Actor::User(name.to_owned()),
                Err(e) => return Err(e.into()),
            },
            None => Actor::User(user_name()),
        };
        Ok(Self {
            global,
            conn,
            actor,
        })
    }

    /// Returns a database context whose writes task history credits to this session's actor.
    pub fn db_context(&self) -> DbContext<'_> {
        DbContext::new(&self.conn, &self.actor)
    }

    /// Returns the project `--project` names.
    pub fn project(&self) -> Result<Project, CliError> {
        let prefix = self
            .global
            .project
            .as_ref()
            .ok_or(CliError::MissingOption("--project"))?;
        Ok(self
            .db_context()
            .projects()
            .find_by_prefix(prefix.as_str())?)
    }

    /// Returns the task `key` names, resolving a bare number against `--project`.
    pub fn task(&self, key: &TaskKey) -> Result<Task, CliError> {
        let (prefix, sequence) = key.resolve(self.global.project.as_ref())?;
        Ok(self
            .db_context()
            .tasks()
            .find_by_display_id(prefix.as_str(), sequence)?)
    }

    /// Returns the agent `--agent` names, registering it on this machine on first use.
    pub fn agent(&self) -> Result<Agent, CliError> {
        let name = self
            .global
            .agent
            .as_deref()
            .ok_or(CliError::MissingOption("--agent"))?;
        Ok(self
            .db_context()
            .agent_service()
            .find_or_register(name, &machine_name())?)
    }

    /// Returns the registered agent `--agent` names, or `None` when it is unset or unknown.
    /// Commands that only act as an agent when one holds the task use it, so a mistyped name
    /// never registers a new agent.
    pub fn known_agent(&self) -> Result<Option<Agent>, CliError> {
        let Some(name) = self.global.agent.as_deref() else {
            return Ok(None);
        };
        match self.db_context().agents().find_by_name(name) {
            Ok(agent) => Ok(Some(agent)),
            Err(Error::NotFound(_)) => Ok(None),
            Err(e) => Err(e.into()),
        }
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

/// Returns the host name used when registering a local worker.
pub(super) fn machine_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|var| std::env::var(var).ok())
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Returns the login name used to credit local human edits.
fn user_name() -> String {
    ["USER", "USERNAME"]
        .iter()
        .find_map(|var| std::env::var(var).ok().filter(|name| !name.is_empty()))
        .unwrap_or_else(|| "user".to_owned())
}

/// [`Names`] maps project and agent IDs to the prefixes and names output shows.
pub struct Names {
    prefixes: HashMap<String, String>,
    agents: HashMap<String, String>,
}

impl Names {
    /// Loads project prefixes and agent names for display in command output.
    pub fn load(db: DbContext) -> error::Result<Self> {
        let prefixes = db
            .projects()
            .list()?
            .into_iter()
            .map(|p| (p.id, p.prefix))
            .collect();
        let agents = db
            .agents()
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

    /// Returns the display key, such as `PEG-14`, or the task ID when its project was
    /// created after `load`.
    pub fn key(&self, task: &Task) -> String {
        match self.prefixes.get(&task.project_id) {
            Some(prefix) => task.display_id(prefix),
            None => task.id.clone(),
        }
    }

    /// Returns `#14` for a task in `project_id`, else its full key such as `API-3`.
    pub fn short_key(&self, task: &Task, project_id: &str) -> String {
        if task.project_id == project_id {
            format!("#{}", task.sequence_number)
        } else {
            self.key(task)
        }
    }

    /// Returns the prefix of project `id`, or `id` when the project is unknown.
    pub fn prefix<'n>(&'n self, id: &'n str) -> &'n str {
        self.prefixes.get(id).map_or(id, String::as_str)
    }

    /// Rewrites `e` to name tasks by key, agents by name, and projects by prefix, as output
    /// does. A task `tasks` cannot load keeps its ID.
    pub fn explain(&self, e: Error, tasks: &TaskRepository) -> Error {
        e.rename_subjects(|subject| match subject {
            Subject::Task(id) => tasks
                .find_by_id(id)
                .map_or_else(|_| id.clone(), |task| self.key(&task)),
            Subject::Agent(id) => self.agent(id).to_owned(),
            Subject::Project(id) => self.prefix(id).to_owned(),
        })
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
