//! The task module defines [`model::Task`] and the rules enforced by
//! [`repository::TaskRepository`]. The repository manages task records, dependencies, leases,
//! history, and review handoffs.

mod dependency;
mod history;
mod lease;
pub mod model;
pub mod repository;
pub mod review;
pub mod rules;
