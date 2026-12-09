// `agent.rs` defines `AgentService`, which resolves the agent a command acts as.

use crate::agent::model::{Agent, RegisterAgent};
use crate::error::{Error, Result};
use crate::store::Store;

/// `AgentService` runs agent use cases on a `Store`.
pub struct AgentService<'a> {
    store: Store<'a>,
}

impl<'a> AgentService<'a> {
    pub fn new(store: Store<'a>) -> Self {
        Self { store }
    }

    /// Returns the agent named `name`, registering it from `machine` with no limits or
    /// capabilities on first use. An existing agent is returned as is, even when registered
    /// from another machine.
    pub fn find_or_register(&self, name: &str, machine: &str) -> Result<Agent> {
        let agents = self.store.agents();
        // One write transaction keeps a concurrent first use from failing on the unique name
        // or re-registering over another caller's limits and capabilities.
        self.store.write(|| match agents.find_by_name(name) {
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
