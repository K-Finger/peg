//! [`DbContext`] gives CLI handlers access to repositories and services that share a connection,
//! clock, and actor. Services combine repository operations through [`DbContext::write`].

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

/// [`DbContext`] shares a [`Connection`], [`Clock`], and [`Actor`] across repositories and services.
/// Task history credits the context's writes to its actor.
#[derive(Clone, Copy)]
pub struct DbContext<'a> {
    pub conn: &'a Connection,
    pub clock: &'a dyn Clock,
    pub actor: &'a Actor,
}

impl<'a> DbContext<'a> {
    /// Returns a context on `conn` that reads the system clock and acts as `actor`.
    pub fn new(conn: &'a Connection, actor: &'a Actor) -> Self {
        Self::with_clock(conn, &time::SYSTEM, actor)
    }

    /// Builds a context that uses the supplied clock for repository timestamps and lease checks.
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
