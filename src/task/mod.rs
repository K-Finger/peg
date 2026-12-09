// The task module holds the domain model (`model.rs`), the claim rules (`rules.rs`), and
// `TaskRepository`, split across `repository.rs` (CRUD), `lease.rs` (leases), and
// `dependency.rs` (dependency edges).

mod dependency;
mod lease;
pub mod model;
pub mod repository;
pub mod rules;
