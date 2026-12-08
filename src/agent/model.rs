// Agent domain model. `AgentRepository` in `repository.rs` persists and queries these types.
// Agents are distributed workers that register with the server, report heartbeats,
// and claim tasks. The server marks agents offline when heartbeats stop arriving.

use serde::Serialize;

use crate::db::sql_enum;

sql_enum! {
    /// `AgentStatus` tracks whether the server considers an agent reachable.
    pub enum AgentStatus {
        Online => "online",
        Offline => "offline",
    }
}

/// `Agent` represents a registered worker that can claim and complete tasks.
/// Each agent has a unique name and reports periodic heartbeats.
#[derive(Debug, Clone, Serialize)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub machine: Option<String>,
    pub token_budget: Option<i64>,
    pub execution_limit: Option<i64>,
    pub status: AgentStatus,
    pub last_heartbeat_at: i64,
    pub created_at: i64,
}

/// Fields required to register a new agent.
pub struct RegisterAgent {
    pub name: String,
    pub machine: Option<String>,
    pub token_budget: Option<i64>,
    pub execution_limit: Option<i64>,
    pub capabilities: Vec<String>,
}
