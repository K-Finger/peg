// Task module: the domain model, the repository, and the claim rules. `repository.rs`
// holds task CRUD, `lease.rs` the lease operations, and `dependency.rs` the dependency
// edges, all as `TaskRepository` methods. `rules.rs` decides when an agent may claim a task.

mod dependency;
mod lease;
pub mod model;
pub mod repository;
pub mod rules;
