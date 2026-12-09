// `store.rs` defines `Store`, the one entry point callers use to reach peg's data. It pairs a
// connection with the clock every write stamps, and hands out repositories and services
// built on that pair.
//
// The boundary rule: an operation on one repository that is atomic on its own is a
// repository method, and anything that composes several writes or repositories, or depends
// on who is acting, is a service method. Repositories enforce every invariant all callers
// must obey (the `task::rules` tables among them), so calling one directly is always safe.

use rusqlite::Connection;

use crate::agent::repository::AgentRepository;
use crate::db;
use crate::error::Result;
use crate::project::repository::ProjectRepository;
use crate::service::agent::AgentService;
use crate::service::task::TaskService;
use crate::task::model::Actor;
use crate::task::repository::TaskRepository;
use crate::time::{self, Clock};

/// `Store` is a connection, clock, and acting party that repositories and services share.
/// Task history credits the store's writes to `actor`.
#[derive(Clone, Copy)]
pub struct Store<'a> {
    pub conn: &'a Connection,
    pub clock: &'a dyn Clock,
    pub actor: &'a Actor,
}

impl<'a> Store<'a> {
    /// Returns a store on `conn` that reads the system clock and acts as `actor`.
    pub fn new(conn: &'a Connection, actor: &'a Actor) -> Self {
        Self::with_clock(conn, &time::SYSTEM, actor)
    }

    pub fn with_clock(conn: &'a Connection, clock: &'a dyn Clock, actor: &'a Actor) -> Self {
        Self { conn, clock, actor }
    }

    pub fn projects(self) -> ProjectRepository<'a> {
        ProjectRepository::with_clock(self.conn, self.clock)
    }

    pub fn agents(self) -> AgentRepository<'a> {
        AgentRepository::with_clock(self.conn, self.clock)
    }

    pub fn tasks(self) -> TaskRepository<'a> {
        TaskRepository::with_clock(self.conn, self.clock, self.actor)
    }

    pub fn task_service(self) -> TaskService<'a> {
        TaskService::new(self)
    }

    pub fn agent_service(self) -> AgentService<'a> {
        AgentService::new(self)
    }

    /// Runs `f` in one write transaction, as `db::immediate` describes.
    pub fn write<T>(self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        db::immediate(self.conn, f)
    }

    /// Runs `f` in one read transaction, so every query it makes sees the same snapshot.
    pub fn snapshot<T>(self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        db::snapshot(self.conn, f)
    }
}
