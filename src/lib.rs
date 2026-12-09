// `lib.rs` is the peg library root. It exposes the database layer, domain models,
// repositories, CLI, and TUI. The binary in `main.rs` and the integration tests in
// `tests/peg` depend on this crate.

pub mod agent;
pub mod cli;
pub mod db;
pub mod error;
pub mod project;
pub mod task;
pub mod time;
pub mod tui;
mod validate;
