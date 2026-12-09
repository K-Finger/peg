// `peg project ...` commands.

use clap::{Args, Subcommand};

use super::{CliError, GlobalArgs};

#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// Create a project.
    Create(CreateArgs),
    /// List projects.
    List,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Project name.
    pub name: String,
}

pub fn run(_global: &GlobalArgs, cmd: ProjectCommand) -> Result<(), CliError> {
    match cmd {
        ProjectCommand::Create(_) => Err(CliError::NotImplemented("project create")),
        ProjectCommand::List => Err(CliError::NotImplemented("project list")),
    }
}
