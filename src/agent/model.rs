//! [`Agent`] identifies a worker that can claim tasks.
//! [`AgentRepository`](super::repository::AgentRepository) stores registrations and availability.

use serde::Serialize;

use crate::db::sql_enum;

sql_enum! {
    /// [`AgentStatus`] records the availability last set by registration, a heartbeat, or a stale-agent scan.
    pub enum AgentStatus {
        Online => "online",
        Offline => "offline",
    }
}

/// [`Agent`] is a registered worker with a unique name that claims and completes tasks.
#[derive(Debug, Clone, Serialize)]
pub struct Agent {
    pub id: String,
    /// Unique worker name used by the CLI.
    pub name: String,
    pub machine: String,
    /// Optional token limit recorded at registration.
    pub token_budget: Option<i64>,
    /// Optional execution limit in seconds recorded at registration.
    pub execution_limit: Option<i64>,
    pub status: AgentStatus,
    /// Unix timestamp of the latest recorded heartbeat, in seconds.
    pub last_heartbeat_at: i64,
    /// Unix timestamp of registration, in seconds.
    pub created_at: i64,
}

/// [`RegisterAgent`] holds the fields `AgentRepository::register` needs.
pub struct RegisterAgent {
    /// Unique worker name used by the CLI.
    pub name: String,
    pub machine: String,
    /// Optional token limit recorded at registration.
    pub token_budget: Option<i64>,
    /// Optional execution limit in seconds recorded at registration.
    pub execution_limit: Option<i64>,
    pub capabilities: Vec<String>,
}
