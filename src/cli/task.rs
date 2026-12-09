// `peg task ...` commands.

use clap::{Args, Subcommand};

use super::key::TaskKey;
use super::{CliError, GlobalArgs};

#[derive(Debug, Subcommand)]
pub enum TaskCommand {
    /// Create a task.
    Create(CreateArgs),
    /// List tasks.
    List,
    /// Show one task.
    Show(TaskRef),
    /// Make a task depend on another: `depend PEG-2 PEG-1` means PEG-2 waits for PEG-1.
    Depend(DependArgs),
    /// List unclaimed tasks whose dependencies are complete.
    Ready,
    /// Claim a task.
    Claim(TaskRef),
    /// Mark a task done.
    Done(TaskRef),
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Task title.
    pub title: String,
}

/// A task key such as `PEG-1`, or `1` when a default project is set.
#[derive(Debug, Args)]
pub struct TaskRef {
    pub key: TaskKey,
}

#[derive(Debug, Args)]
pub struct DependArgs {
    /// The task that waits.
    pub task: TaskKey,
    /// The task it depends on.
    pub depends_on: TaskKey,
}

pub fn run(_global: &GlobalArgs, cmd: TaskCommand) -> Result<(), CliError> {
    let name = match cmd {
        TaskCommand::Create(_) => "task create",
        TaskCommand::List => "task list",
        TaskCommand::Show(_) => "task show",
        TaskCommand::Depend(_) => "task depend",
        TaskCommand::Ready => "task ready",
        TaskCommand::Claim(_) => "task claim",
        TaskCommand::Done(_) => "task done",
    };
    Err(CliError::NotImplemented(name))
}
