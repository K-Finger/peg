//! `cli/mod.rs` defines every `peg` command with clap and dispatches each to its handler.
//! Each command group's file owns its argument structs and `run`, and handlers share a
//! `Session` from `session.rs`.

mod agent;
mod board;
pub mod key;
mod network;
mod onboarding;
mod project;
mod session;
mod task;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// `GlobalArgs` holds the options available to every command.
#[derive(Debug, clap::Args)]
pub struct GlobalArgs {
    /// Emit JSON instead of compact text.
    #[arg(long, global = true)]
    pub json: bool,

    /// Database path. Defaults to `~/.peg/peg.db`.
    #[arg(long, global = true, env = "PEG_DB", value_name = "PATH")]
    pub db: Option<PathBuf>,

    /// Default project prefix, so tasks can be given as `14` instead of `PEG-14`.
    #[arg(long, global = true, env = "PEG_PROJECT", value_name = "PREFIX")]
    pub project: Option<key::Prefix>,

    /// Agent name to claim and complete tasks as. Registered on first use.
    #[arg(long, global = true, env = "PEG_AGENT", value_name = "NAME")]
    pub agent: Option<String>,
}

/// `Cli` pairs the selected command with the global options parsed by clap.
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

/// `Command` selects the handler for a top-level Peg command.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Connect this repository to a Peg project.
    Init { prefix: Option<key::Prefix> },
    /// Resume this worker's assignment or claim a ready task.
    Work(onboarding::WorkArgs),
    /// Claim work and report outcomes.
    #[command(subcommand)]
    Agent(agent::AgentCommand),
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

/// [`CliError`] is why a command failed. `main` prints it to stderr, as JSON with `--json`,
/// and exits with `exit_code`.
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

    #[error("{message}")]
    Remote { kind: String, message: String },

    /// An edit made in the user's editor that could not be saved, kept in `file`.
    #[error("{source}; your text is in {}", file.display())]
    Unsaved {
        source: Box<CliError>,
        file: std::path::PathBuf,
    },
}

impl CliError {
    /// Returns the process exit status: 2 for bad input, as clap uses for usage errors, 3 when
    /// something named does not exist, 4 for a refused write that may succeed once the
    /// conflicting state changes, and 1 for everything else.
    pub fn exit_code(&self) -> u8 {
        match self.kind() {
            "invalid_input" => 2,
            "not_found" => 3,
            "conflict" => 4,
            _ => 1,
        }
    }

    /// Returns a stable name for the kind of failure, for scripts reading `--json` errors.
    pub fn kind(&self) -> &str {
        use crate::error::Error;
        match self {
            Self::Peg(Error::NotFound(_)) => "not_found",
            Self::Peg(Error::Conflict(_) | Error::HeldBy { .. }) => "conflict",
            Self::Peg(Error::InvalidInput(_) | Error::ForeignKey(_) | Error::CyclicDependency)
            | Self::MissingOption(_) => "invalid_input",
            Self::Peg(Error::Database(_) | Error::TransactionAborted(_)) => "database",
            Self::Io(_) | Self::NoHome => "environment",
            Self::Json(_) => "internal",
            Self::Remote { kind, .. } => kind,
            Self::Unsaved { source, .. } => source.kind(),
        }
    }
}

/// Routes a parsed command to its handler.
pub fn run(cli: Cli) -> Result<(), CliError> {
    let mut global = cli.global;
    if global.project.is_none()
        && !matches!(
            cli.command,
            Command::Init { .. } | Command::Serve(_) | Command::Project(_)
        )
    {
        global.project = onboarding::project()?;
    }
    match cli.command {
        Command::Init { prefix } => onboarding::init(&global, prefix),
        Command::Work(args) => onboarding::work(global, args),
        Command::Agent(cmd) => agent::run(&global, cmd),
        Command::Project(cmd) => project::run(&global, cmd),
        Command::Task(cmd) => task::run(&global, cmd),
        Command::Board => board::run(&global),
        Command::Serve(args) => network::serve(&global, args),
        Command::Connect(args) => network::connect(&global, args),
    }
}
