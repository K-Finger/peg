// The service module holds peg's use cases: operations that compose several repository
// writes, or that depend on who is acting, such as creating a task with its prerequisites in
// one transaction or changing an active task's status for the agent holding it. Callers reach
// services and repositories through `Store`, which states the boundary rule. Services never
// format output, so their callers decide how tasks and agents are named.

pub mod agent;
pub mod task;
