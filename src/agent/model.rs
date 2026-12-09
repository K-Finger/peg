// `model.rs` defines the agent types that `AgentRepository` persists. Agents are workers
// that register with the server, send heartbeats, and claim tasks.

use serde::Serialize;

use crate::db::sql_enum;

sql_enum! {
    /// `AgentStatus` records whether the server considers an agent reachable. The server
    /// marks an agent offline when its heartbeats stop.
    pub enum AgentStatus {
        Online => "online",
        Offline => "offline",
    }
}

/// `Agent` is a registered worker with a unique name that claims and completes tasks.
#[derive(Debug, Clone, Serialize)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub machine: String,
    pub token_budget: Option<i64>,
    pub execution_limit: Option<i64>,
    pub status: AgentStatus,
    pub last_heartbeat_at: i64,
    pub created_at: i64,
}

/// `RegisterAgent` holds the fields `AgentRepository::register` needs.
pub struct RegisterAgent {
    pub name: String,
    pub machine: String,
    pub token_budget: Option<i64>,
    pub execution_limit: Option<i64>,
    pub capabilities: Vec<String>,
}
