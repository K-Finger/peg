// Integration test suite for the `peg` library, compiled as one test binary so `cargo test`
// links once. Each module covers one component: `db` (connections, errors, SQL enums),
// `project`, `agent`, `task`, `lease` (claim and completion under network and clock faults),
// `concurrency` (competing connections on a shared file database), `query_plan` (index
// usage of every repository statement), `recovery` (crashes, full disks, corruption, and
// backups), `cli` (the `peg` binary), `tui` (board panels and keys), and `bench` (ignored throughput benchmarks).

mod agent;
mod bench;
mod cli;
mod common;
mod concurrency;
mod db;
mod lease;
mod project;
mod query_plan;
mod recovery;
mod task;
mod tui;
