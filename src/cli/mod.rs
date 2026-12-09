// CLI module: the clap definition of every `peg` command and the dispatcher that routes a
// parsed command to its handler. Each command group lives in its own file and owns both
// its argument structs and its `run` function, so adding a command touches one file here
// plus one variant below. The helpers at the bottom open the database and resolve the
// project, task keys, and agent that handlers share. The TUI lives in the `tui` module
// and is only launched from `board`.

mod board;
pub mod key;
mod network;
mod project;
mod task;

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use rusqlite::Connection;
use serde::Serialize;

use crate::agent::model::{Agent, RegisterAgent};
use crate::agent::repository::AgentRepository;
use crate::db;
use crate::error::Error;
use crate::project::model::Project;
use crate::project::repository::ProjectRepository;
use crate::task::model::Task;
use crate::task::repository::TaskRepository;
use key::TaskKey;

/// Database location under the home directory when neither `--db` nor `PEG_DB` is set.
/// One database per user lets a board span every project and repository.
const DEFAULT_DB: &str = ".peg/peg.db";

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

/// Opens the database at `--db`, or at `DEFAULT_DB` under the home directory, creating
/// its directory if needed.
fn open_db(global: &GlobalArgs) -> Result<Connection, CliError> {
    let path = match &global.db {
        Some(path) => path.clone(),
        None => {
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .ok_or(CliError::NoHome)?;
            let path = PathBuf::from(home).join(DEFAULT_DB);
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            path
        }
    };
    Ok(db::open(&path.to_string_lossy())?)
}

/// The project named by `--project`, which commands without a task key require.
fn project(conn: &Connection, global: &GlobalArgs) -> Result<Project, CliError> {
    let prefix = global
        .project
        .as_deref()
        .ok_or(CliError::MissingOption("--project"))?;
    Ok(ProjectRepository::new(conn).find_by_prefix(prefix)?)
}

/// Looks up the task `key` names, resolving a bare number against `--project`.
fn find_task(conn: &Connection, global: &GlobalArgs, key: &TaskKey) -> Result<Task, CliError> {
    let (prefix, sequence) = key.resolve(global.project.as_deref())?;
    Ok(TaskRepository::new(conn).find_by_display_id(&prefix, sequence)?)
}

/// The agent named by `--agent`, registered on this machine the first time it is used.
fn agent(conn: &Connection, global: &GlobalArgs) -> Result<Agent, CliError> {
    let name = global
        .agent
        .as_deref()
        .ok_or(CliError::MissingOption("--agent"))?;
    let agents = AgentRepository::new(conn);
    match agents.find_by_name(name) {
        Err(Error::NotFound(_)) => Ok(agents.register(RegisterAgent {
            name: name.to_owned(),
            machine: machine_name(),
            token_budget: None,
            execution_limit: None,
            capabilities: Vec::new(),
        })?),
        found => Ok(found?),
    }
}

fn machine_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|var| std::env::var(var).ok())
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Prints `value` as JSON with `--json`, else the compact `text`.
fn emit<T: Serialize>(
    global: &GlobalArgs,
    value: &T,
    text: impl FnOnce() -> String,
) -> Result<(), CliError> {
    if global.json {
        println!("{}", serde_json::to_string(value)?);
    } else {
        let text = text();
        if !text.is_empty() {
            println!("{text}");
        }
    }
    Ok(())
}
