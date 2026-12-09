// The service module holds peg's use cases: operations that span several repository calls
// or several repositories, such as creating a task with its prerequisites in one transaction
// or loading a task with its dependency edges. The CLI and board call services, and services
// call the repositories, which own all SQL. Services never format output, so their callers
// decide how tasks and agents are named.

pub mod agent;
pub mod task;
