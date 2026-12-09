// Integration tests for the `peg` library, compiled as one binary so `cargo test` links once.
// Each module covers one component: `db` (connections, errors, SQL enums), `project`, `agent`,
// `task`, `lease` (claims under network and clock faults), `service` (use cases spanning
// repositories), `concurrency` (competing connections), `query_plan` (index usage),
// `recovery` (crashes, full disks, corruption, backups), `cli` (the `peg` binary), `tui`
// (board panels and keys), and `bench` (ignored).

mod agent;
mod bench;
mod cli;
mod common;
mod concurrency;
mod db;
mod history;
mod lease;
mod project;
mod query_plan;
mod recovery;
mod rules;
mod service;
mod task;
mod tui;
