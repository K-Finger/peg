// CLI module: the clap definition of every `peg` command and the dispatcher that routes a
// parsed command to its handler. Each command group lives in its own file and owns both
// its argument structs and its `run` function, so adding a command touches one file here
// plus one variant below. Handlers share a `Session` (see `session.rs`). The TUI lives in
// the `tui` module and is only launched from `board`.

mod board;
pub mod key;
mod network;
mod project;
mod session;
mod task;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// Global options shared by every command, flattened into `Cli`.
#[derive(Debug, clap::Args)]
pub struct GlobalArgs {
    /// Emit JSON instead of compact text.
    #[arg(long, global = true)]
    pub json: bool,

    /// Path to the database file [default: ~/.peg/peg.db].
    #[arg(long, global = true, env = "PEG_DB", value_name = "PATH")]
    pub db: Option<PathBuf>,

    /// Default project prefix, so tasks can be given as `14` instead of `PEG-14`.
    #[arg(long, global = true, env = "PEG_PROJECT", value_name = "PREFIX", value_parser = key::parse_project)]
    pub project: Option<String>,

    /// Agent name to claim and complete tasks as. Registered on first use.
    #[arg(long, global = true, env = "PEG_AGENT", value_name = "NAME")]
    pub agent: Option<String>,
}

#[derive(Debug, Parser)]
#[command(
    name = "peg",
    version,
    about = "Token-efficient agent orchestration and project management"
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalArgs,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Manage projects.
    #[command(subcommand)]
    Project(project::ProjectCommand),
    /// Manage tasks.
    #[command(subcommand)]
    Task(task::TaskCommand),
    /// Open the Kanban board.
    Board,
    /// Run the central server.
    Serve(network::ServeArgs),
    /// Connect to a remote server.
    Connect(network::ConnectArgs),
}

/// Why a command did not complete. `main` prints it to stderr and exits non-zero.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error(transparent)]
    Peg(#[from] crate::error::Error),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error("{0} is required (or set its environment variable)")]
    MissingOption(&'static str),

    #[error("no home directory to put the database in; pass --db or set PEG_DB")]
    NoHome,

    #[error("`peg {0}` is not implemented yet")]
    NotImplemented(&'static str),
}

/// Routes a parsed command to its handler.
pub fn run(cli: Cli) -> Result<(), CliError> {
    let global = cli.global;
    match cli.command {
        Command::Project(cmd) => project::run(&global, cmd),
        Command::Task(cmd) => task::run(&global, cmd),
        Command::Board => board::run(&global),
        Command::Serve(args) => network::serve(&global, args),
        Command::Connect(args) => network::connect(&global, args),
    }
}
