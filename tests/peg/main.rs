//! This integration test binary covers Peg's repositories, services, CLI, and TUI. Cargo links
//! the suites together so they can share fixtures and one test runner.

mod agent;
mod bench;
mod cli;
mod common;
mod concurrency;
mod db;
mod editor;
mod history;
mod lease;
mod project;
mod query_plan;
mod recovery;
mod rules;
mod service;
mod task;
mod text_area;
mod tui;
