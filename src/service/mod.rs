//! The service module coordinates repository operations for the CLI and board.
//! [`DbContext`](crate::db_context::DbContext) supplies the transaction, actor, and clock for
//! each operation.

pub mod agent;
pub mod task;
