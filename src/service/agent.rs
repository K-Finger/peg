// `agent.rs` defines `AgentService`, which resolves the agent a command acts as.

use rusqlite::Connection;

use crate::agent::model::{Agent, RegisterAgent};
use crate::agent::repository::AgentRepository;
use crate::db;
use crate::error::{Error, Result};
use crate::time::{self, Clock};

/// `AgentService` runs agent use cases on top of `AgentRepository`.
pub struct AgentService<'a> {
    conn: &'a Connection,
    agents: AgentRepository<'a>,
}

impl<'a> AgentService<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self::with_clock(conn, &time::SYSTEM)
    }

    pub fn with_clock(conn: &'a Connection, clock: &'a dyn Clock) -> Self {
        Self {
            conn,
            agents: AgentRepository::with_clock(conn, clock),
        }
    }

    /// Returns the agent named `name`, registering it from `machine` with no limits or
    /// capabilities on first use. An existing agent is returned as is, even when registered
    /// from another machine.
    pub fn find_or_register(&self, name: &str, machine: &str) -> Result<Agent> {
        // One write transaction keeps a concurrent first use from failing on the unique name
        // or re-registering over another caller's limits and capabilities.
        db::immediate(self.conn, || match self.agents.find_by_name(name) {
            Err(Error::NotFound(_)) => self.agents.register(RegisterAgent {
                name: name.to_owned(),
                machine: machine.to_owned(),
                token_budget: None,
                execution_limit: None,
                capabilities: Vec::new(),
            }),
            found => found,
        })
    }
}
