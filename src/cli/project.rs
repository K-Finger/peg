//! The project CLI creates and lists projects through
//! [`ProjectRepository`](crate::project::repository::ProjectRepository).

use clap::{Args, Subcommand};
use serde::Serialize;

use super::key::Prefix;
use super::session::Session;
use super::{CliError, GlobalArgs};
use crate::project::model::{CreateProject, Project};

/// [`ProjectCommand`] selects a project operation.
#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// Create a project.
    Create(CreateArgs),
    /// List projects.
    List,
}

/// `CreateArgs` supplies the prefix, name, and description for a new project.
#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Task key prefix, e.g. `PEG` for tasks PEG-1, PEG-2, ...
    pub prefix: Prefix,
    /// Project name. Defaults to the prefix.
    pub name: Option<String>,
    /// What the project is for.
    #[arg(long, short)]
    pub description: Option<String>,
}

/// [`ProjectView`] is the printed form of a [`Project`], without the database ID.
#[derive(Serialize)]
struct ProjectView<'a> {
    prefix: &'a str,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
}

impl<'a> From<&'a Project> for ProjectView<'a> {
    fn from(p: &'a Project) -> Self {
        Self {
            prefix: &p.prefix,
            name: &p.name,
            description: p.description.as_deref(),
        }
    }
}

/// Runs the selected project operation and prints its result.
pub fn run(global: &GlobalArgs, cmd: ProjectCommand) -> Result<(), CliError> {
    let session = Session::open(global)?;
    let projects = session.db_context().projects();
    match cmd {
        ProjectCommand::Create(args) => {
            let prefix = args.prefix.into_string();
            let project = projects.create(CreateProject {
                name: args.name.unwrap_or_else(|| prefix.clone()),
                prefix,
                description: args.description,
            })?;
            session.emit(&ProjectView::from(&project), || project.prefix.clone())
        }
        ProjectCommand::List => {
            let list = projects.list()?;
            let views: Vec<ProjectView> = list.iter().map(ProjectView::from).collect();
            session.emit(&views, || {
                list.iter()
                    .map(|p| format!("{}  {}", p.prefix, p.name))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
    }
}
