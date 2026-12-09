// The task module holds the domain model (`model.rs`), the claim rules (`rules.rs`), and
// `TaskRepository`, split across `repository.rs` (CRUD), `lease.rs` (leases),
// `dependency.rs` (dependency edges), and `history.rs` (activity events).

mod dependency;
mod history;
mod lease;
pub mod model;
pub mod repository;
pub mod rules;
