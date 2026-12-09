// `project.rs` implements `peg project create` and `peg project list`.

use clap::{Args, Subcommand};
use serde::Serialize;

use super::session::Session;
use super::{CliError, GlobalArgs, key};
use crate::project::model::{CreateProject, Project};
use crate::project::repository::ProjectRepository;

#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// Create a project.
    Create(CreateArgs),
    /// List projects.
    List,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Task key prefix, e.g. `PEG` for tasks PEG-1, PEG-2, ...
    #[arg(value_parser = key::parse_project)]
    pub prefix: String,
    /// Project name. Defaults to the prefix.
    pub name: Option<String>,
    /// What the project is for.
    #[arg(long, short)]
    pub description: Option<String>,
}

/// `ProjectView` is the printed form of a `Project`, without the database ID.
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

pub fn run(global: &GlobalArgs, cmd: ProjectCommand) -> Result<(), CliError> {
    let session = Session::open(global)?;
    let projects = ProjectRepository::new(&session.conn);
    match cmd {
        ProjectCommand::Create(args) => {
            let project = projects.create(CreateProject {
                name: args.name.unwrap_or_else(|| args.prefix.clone()),
                prefix: args.prefix,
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
