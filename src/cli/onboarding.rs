//! The onboarding commands bind a checkout to a project and return a worker's assignment.
//! The checkout stores only the project prefix. SQLite keeps the lease for each worker.

use super::{
    CliError, GlobalArgs,
    agent::{self, AgentCommand},
    key::Prefix,
    network,
    session::{Session, machine_name},
};
use crate::{db, error::Error, project::model::CreateProject};
use clap::Args;
use serde::Deserialize;
use serde_json::json;
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const CONFIG: &str = ".peg.toml";
const INSTRUCTION: &str =
    "When asked to take a task from Peg, run `peg work` and follow the returned task brief.";
const BRIEF: &str = "Implement this task against its acceptance criteria and submit your result for human review. If blocked, report the reason. Renew before the lease expires if work continues.";

/// `Config` stores the project prefix shared by workers in this checkout.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    project: String,
}

/// `WorkArgs` identifies the worker across invocations and selects an optional remote host.
#[derive(Debug, Args)]
pub struct WorkArgs {
    /// Worker identity to resume. Defaults to the agent name or coding session ID when available.
    #[arg(long, env = "PEG_WORK_SESSION")]
    session: Option<String>,
    /// Forwarded address of the planning machine's Peg listener.
    #[arg(long, env = "PEG_SERVER")]
    server: Option<String>,
}

/// Finds the nearest binding, stopping at the checkout boundary even for Git worktrees.
fn locate() -> Result<(PathBuf, Option<Prefix>), CliError> {
    let cwd = env::current_dir()?;
    for dir in cwd.ancestors() {
        let path = dir.join(CONFIG);
        match fs::read_to_string(&path) {
            Ok(contents) => {
                let config: Config = toml::from_str(&contents).map_err(|e| invalid(&path, e))?;
                let prefix = config
                    .project
                    .parse()
                    .map_err(|e: String| invalid(&path, e))?;
                return Ok((dir.to_owned(), Some(prefix)));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        if dir.join(".git").try_exists()? {
            return Ok((dir.to_owned(), None));
        }
    }
    Ok((cwd, None))
}

fn invalid(path: &Path, reason: impl std::fmt::Display) -> CliError {
    Error::InvalidInput(format!("{}: {reason}", path.display()).into()).into()
}

/// Reads the default project for a command issued inside a connected checkout.
pub(super) fn project() -> Result<Option<Prefix>, CliError> {
    Ok(locate()?.1)
}

/// Creates or selects the project and publishes a complete config without overwriting another binding.
pub(super) fn init(global: &GlobalArgs, prefix: Option<Prefix>) -> Result<(), CliError> {
    let (root, existing) = locate()?;
    let path = root.join(CONFIG);
    let name = root.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let prefix = match prefix
        .or_else(|| global.project.clone())
        .or_else(|| existing.clone())
    {
        Some(prefix) => prefix,
        None => name
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .parse()
            .map_err(|_| {
                Error::InvalidInput("supply a project prefix with peg init PREFIX".into())
            })?,
    };
    if let Some(old) = &existing
        && old != &prefix
    {
        return Err(Error::Conflict(
            format!("{} already selects project {old}", path.display()).into(),
        )
        .into());
    }
    let session = Session::open(global)?;
    let projects = session.db_context().projects();
    match projects.find_by_prefix(prefix.as_str()) {
        Ok(_) => (),
        Err(Error::NotFound(_)) => {
            projects.create(CreateProject {
                name: if name.is_empty() {
                    prefix.to_string()
                } else {
                    name.to_owned()
                },
                prefix: prefix.to_string(),
                description: None,
            })?;
        }
        Err(err) => return Err(err.into()),
    }
    if existing.is_none() {
        let mut file = NamedTempFile::new_in(&root)?;
        writeln!(file, "project = \"{prefix}\"")?;
        if let Err(err) = file.persist_noclobber(&path)
            && (err.error.kind() != io::ErrorKind::AlreadyExists
                || project()?.as_ref() != Some(&prefix))
        {
            return Err(err.error.into());
        }
    }
    session.emit(&json!({"project":prefix.as_str(),"config":path,"instruction":INSTRUCTION}), || format!(
        "Project {prefix} configured in {}\nAdd this line to your agent guide:\n{INSTRUCTION}", path.display()))
}

/// Returns the current assignment along with commands scoped to its agent, database and lease.
pub(super) fn work(mut global: GlobalArgs, args: WorkArgs) -> Result<(), CliError> {
    let project = global
        .project
        .as_ref()
        .ok_or_else(|| Error::InvalidInput("run peg init in the repository first".into()))?
        .to_string();
    let name = args
        .session
        .or(global.agent.take())
        .or_else(|| {
            env::var("CODEX_THREAD_ID")
                .ok()
                .filter(|id| !id.is_empty())
                .map(|id| format!("codex-{id}"))
        })
        .unwrap_or_else(|| format!("worker-{}", db::new_id()));
    global.agent = Some(name.clone());
    let mut base = vec![
        "peg".to_owned(),
        "--project".into(),
        project,
        "--agent".into(),
        name.clone(),
    ];
    if let Some(path) = &global.db
        && args.server.is_none()
    {
        base.extend([
            "--db".into(),
            std::path::absolute(path)?.to_string_lossy().into_owned(),
        ]);
    }
    let mut resume = base.clone();
    resume.extend(["work".into(), "--session".into(), name.clone()]);
    let mut packet = if let Some(server) = args.server {
        resume.extend(["--server".into(), server.clone()]);
        base.extend(["connect".into(), server.clone()]);
        network::request(&global, &server, AgentCommand::Work)?
    } else {
        agent::execute(&global, AgentCommand::Work, &machine_name())?
    };
    if packet.is_null() {
        println!(
            "{}",
            if global.json {
                "null"
            } else {
                "No ready tasks."
            }
        );
        return Ok(());
    }
    let (Some(key), Some(lease)) = (packet["task"]["key"].as_str(), packet["lease_id"].as_str())
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "worker response is missing its task key or lease ID",
        )
        .into());
    };
    let action = |verb: &str, extra: &[&str]| {
        base.iter()
            .map(String::as_str)
            .chain(["agent", verb, key, "--lease-id", lease])
            .chain(extra.iter().copied())
            .map(shell_arg)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let commands = json!({
        "resume":resume.iter().map(|s|shell_arg(s)).collect::<Vec<_>>().join(" "),
        "renew": action("renew",&[]),
        "submit": action("submit",&["--summary","Describe your change","--checks","Describe your checks"]),
        "release": action("release",&[]),
        "block": action("release",&["--blocker","Describe the blocker"])
    });
    if global.json {
        packet["instructions"] = json!(BRIEF);
        packet["session"] = json!(name);
        packet["commands"] = commands;
        println!("{packet}");
    } else {
        println!("{BRIEF}");
        println!("{}", serde_json::to_string_pretty(&packet["task"])?);
        println!(
            "Worker: {name}\nServer time: {} (Unix seconds)",
            packet["server_time"]
        );
        println!("Use your own summary, checks, or blocker in these commands:");
        for verb in ["submit", "block", "renew", "release", "resume"] {
            println!("{}", commands[verb].as_str().unwrap());
        }
    }
    Ok(())
}

/// Quotes generated commands for PowerShell on Windows and POSIX shells elsewhere.
fn shell_arg(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:./".contains(&b))
    {
        return arg.into();
    }
    #[cfg(windows)]
    let escaped: String = arg
        .chars()
        .flat_map(|ch| {
            matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}')
                .then_some('\'')
                .into_iter()
                .chain([ch])
        })
        .collect();
    #[cfg(not(windows))]
    let escaped = arg.replace('\'', "'\\''");
    format!("'{escaped}'")
}
