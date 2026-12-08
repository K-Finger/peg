// Task module: the domain model, the repository, and the SQL predicates the repository
// files share. `repository.rs` holds task CRUD, `lease.rs` the lease operations, and
// `dependency.rs` the dependency edges, all as `TaskRepository` methods. The macros are
// defined above the module declarations so every file below can use them.

/// Expands to a SQL predicate that holds when every prerequisite of the task aliased `t`
/// is finished: done, or canceled unless it is a milestone. A canceled milestone keeps
/// blocking, so rejecting a sign-off never releases the work behind it. `ready!` and the
/// milestone sign-off guard in `update` share it.
macro_rules! prerequisites_finished {
    () => {
        "NOT EXISTS (
            SELECT 1 FROM task_dependencies td
            JOIN tasks dep ON dep.id = td.depends_on_id
            WHERE td.task_id = t.id AND dep.status != 'done'
              AND (dep.status != 'canceled' OR dep.is_milestone = 1)
        )"
    };
}

/// Expands to a SQL predicate that holds when an agent may claim the task aliased `t`: it
/// is todo, unclaimed, not a milestone, and every prerequisite is finished.
/// `list_ready`, `claim`, and `claim_next` share it so a claim re-checks readiness.
macro_rules! ready {
    () => {
        concat!(
            "t.status = 'todo' AND t.claimed_by IS NULL AND t.is_milestone = 0 AND ",
            prerequisites_finished!()
        )
    };
}

mod dependency;
mod lease;
pub mod model;
pub mod repository;
