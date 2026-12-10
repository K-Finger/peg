//! `agent.rs` defines [`AgentService`], which resolves the agent a command acts as.

use crate::agent::model::{Agent, RegisterAgent};
use crate::db_context::DbContext;
use crate::error::{Error, Result};

/// [`AgentService`] runs agent use cases on a [`DbContext`].
pub struct AgentService<'a> {
    db: DbContext<'a>,
}

impl<'a> AgentService<'a> {
    /// Creates an agent service using the supplied context for registration.
    pub fn new(db: DbContext<'a>) -> Self {
        Self { db }
    }

    /// Returns the agent named `name`, registering it from `machine` with no limits or
    /// capabilities on first use. An existing agent is returned as is, even when registered
    /// from another machine.
    pub fn find_or_register(&self, name: &str, machine: &str) -> Result<Agent> {
        let agents = self.db.agents();
        // One write transaction keeps a concurrent first use from failing on the unique name
        // or re-registering over another caller's limits and capabilities.
        self.db.write(|| match agents.find_by_name(name) {
            Err(Error::NotFound(_)) => agents.register(RegisterAgent {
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
