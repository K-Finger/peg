// What every command handler shares. `Session` holds the global options and the open
// database, and resolves the project, task keys, and agent they name. `Names` maps
// database IDs to the project prefixes and agent names that output shows instead.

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
use crate::task::model::Task;
use crate::task::repository::TaskRepository;

/// Database location under the home directory when neither `--db` nor `PEG_DB` is set.
/// One database per user lets a board span every project and repository.
const DEFAULT_DB: &str = ".peg/peg.db";

/// `Session` is one command's context: the global options and an open database.
pub struct Session<'a> {
    pub global: &'a GlobalArgs,
    pub conn: Connection,
}

impl<'a> Session<'a> {
    /// Opens the database at `--db`, or at `DEFAULT_DB` under the home directory, creating
    /// its directory if needed. Expired leases are recovered first, since no server runs
    /// to do it, so a crashed agent's task is claimable again by the next command.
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
        TaskRepository::new(&conn).recover_expired_leases()?;
        Ok(Self { global, conn })
    }

    pub fn tasks(&self) -> TaskRepository<'_> {
        TaskRepository::new(&self.conn)
    }

    /// The project named by `--project`, which commands without a task key require.
    pub fn project(&self) -> Result<Project, CliError> {
        let prefix = self
            .global
            .project
            .as_deref()
            .ok_or(CliError::MissingOption("--project"))?;
        Ok(ProjectRepository::new(&self.conn).find_by_prefix(prefix)?)
    }

    /// The task `key` names, resolving a bare number against `--project`.
    pub fn task(&self, key: &TaskKey) -> Result<Task, CliError> {
        let (prefix, sequence) = key.resolve(self.global.project.as_deref())?;
        Ok(self.tasks().find_by_display_id(&prefix, sequence)?)
    }

    /// The agent named by `--agent`, registered on this machine the first time it is used.
    pub fn agent(&self) -> Result<Agent, CliError> {
        let name = self
            .global
            .agent
            .as_deref()
            .ok_or(CliError::MissingOption("--agent"))?;
        let agents = AgentRepository::new(&self.conn);
        match agents.find_by_name(name) {
            Err(Error::NotFound(_)) => Ok(agents.register(RegisterAgent {
                name: name.to_owned(),
                machine: machine_name(),
                token_budget: None,
                execution_limit: None,
                capabilities: Vec::new(),
            })?),
            found => Ok(found?),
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

fn machine_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|var| std::env::var(var).ok())
        .unwrap_or_else(|| "unknown".to_owned())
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

    /// Adds an agent registered after loading, so its name can be printed.
    pub fn remember(&mut self, agent: &Agent) {
        self.agents.insert(agent.id.clone(), agent.name.clone());
    }

    /// The display key, such as `PEG-14`.
    pub fn key(&self, task: &Task) -> String {
        task.display_id(&self.prefixes[&task.project_id])
    }

    /// `#14` for a task in `project_id`, else its full key such as `API-3`.
    pub fn short_key(&self, task: &Task, project_id: &str) -> String {
        if task.project_id == project_id {
            format!("#{}", task.sequence_number)
        } else {
            self.key(task)
        }
    }

    /// The name of agent `id`, or the ID itself for an agent not loaded.
    pub fn agent<'n>(&'n self, id: &'n str) -> &'n str {
        self.agents.get(id).map_or(id, String::as_str)
    }

    /// The name of the agent holding `task`, if any.
    pub fn assignee(&self, task: &Task) -> Option<String> {
        task.claimed_by
            .as_deref()
            .map(|id| self.agent(id).to_owned())
    }
}
