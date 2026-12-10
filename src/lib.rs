//! `lib.rs` is the peg library root. It exposes the database layer, domain models,
//! repositories, services, CLI, and TUI. The binary in `main.rs` and the integration tests in
//! `tests/peg` depend on this crate.

pub mod agent;
pub mod cli;
pub mod db;
pub mod db_context;
pub mod editor;
pub mod error;
pub mod project;
pub mod service;
pub mod task;
pub mod time;
pub mod tui;
mod validate;
