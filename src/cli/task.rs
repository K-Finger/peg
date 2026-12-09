// `peg task ...` commands. Text output is compact for agents reading it; `--json` emits the
// same fields as JSON. Tasks are named by display key (PEG-14) and agents by name, never
// by database ID.

use std::collections::HashMap;

use clap::{Args, Subcommand};
use rusqlite::Connection;
use serde::Serialize;

use super::key::TaskKey;
use super::{CliError, GlobalArgs, agent, emit, find_task, open_db, project};
use crate::agent::repository::AgentRepository;
use crate::error::{self, Error};
use crate::project::repository::ProjectRepository;
use crate::task::model::{CreateTask, Priority, Task, TaskStatus, UpdateTask};
use crate::task::repository::{DEFAULT_READY_LIMIT, TaskRepository};

/// Lease length when `claim` is not given `--lease`, in seconds.
const DEFAULT_LEASE_SECS: i64 = 15 * 60;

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
    Claim(ClaimArgs),
    /// Mark a task done.
    Done(TaskRef),
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Task title.
    pub title: String,
    /// Longer description of the work.
    #[arg(long, short)]
    pub description: Option<String>,
    /// Acceptance criteria, one per line.
    #[arg(long)]
    pub criteria: Option<String>,
    /// Priority: p0-p3, or urgent, high, medium, low.
    #[arg(long, short, default_value = "medium", value_parser = parse_priority)]
    pub priority: Priority,
    /// Make this a human sign-off checkpoint that agents never claim.
    #[arg(long)]
    pub milestone: bool,
    /// A task this one waits for. Repeat for several.
    #[arg(long, value_name = "TASK")]
    pub depends_on: Vec<TaskKey>,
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

#[derive(Debug, Args)]
pub struct ClaimArgs {
    pub key: TaskKey,
    /// Seconds until the lease expires unless renewed (at most 1800).
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_LEASE_SECS)]
    pub lease: i64,
}

fn parse_priority(s: &str) -> Result<Priority, String> {
    match s.to_ascii_lowercase().as_str() {
        "p0" | "urgent" => Ok(Priority::Urgent),
        "p1" | "high" => Ok(Priority::High),
        "p2" | "medium" => Ok(Priority::Medium),
        "p3" | "low" => Ok(Priority::Low),
        _ => Err(format!(
            "invalid priority '{s}': expected p0-p3 or urgent, high, medium, low"
        )),
    }
}

pub fn run(global: &GlobalArgs, cmd: TaskCommand) -> Result<(), CliError> {
    let conn = open_db(global)?;
    let tasks = TaskRepository::new(&conn);
    let names = Names::load(&conn)?;
    match cmd {
        TaskCommand::Create(args) => {
            let project = project(&conn, global)?;
            // Resolve every prerequisite first so a bad key creates nothing.
            let prerequisites = args
                .depends_on
                .iter()
                .map(|key| find_task(&conn, global, key))
                .collect::<Result<Vec<_>, _>>()?;
            let task = tasks.create(CreateTask {
                id: None,
                project_id: project.id,
                parent_task_id: None,
                title: args.title,
                description: args.description,
                acceptance_criteria: args.criteria,
                priority: args.priority,
                is_milestone: args.milestone,
            })?;
            for prerequisite in &prerequisites {
                tasks.add_dependency(&task.id, &prerequisite.id)?;
            }
            let view = names.summary(&task);
            emit(global, &view, || view.key.clone())
        }
        TaskCommand::List => {
            let project = project(&conn, global)?;
            print_list(global, &names, &tasks.list_by_project(&project.id)?)
        }
        TaskCommand::Ready => {
            let project = project(&conn, global)?;
            let ready = tasks.list_ready(&project.id, DEFAULT_READY_LIMIT)?;
            print_list(global, &names, &ready)
        }
        TaskCommand::Show(r) => {
            let task = find_task(&conn, global, &r.key)?;
            let view = names.detail(&tasks, &task)?;
            emit(global, &view, || view.text())
        }
        TaskCommand::Depend(args) => {
            let task = find_task(&conn, global, &args.task)?;
            let prerequisite = find_task(&conn, global, &args.depends_on)?;
            tasks.add_dependency(&task.id, &prerequisite.id)?;
            let view = names.detail(&tasks, &task)?;
            let (waiter, waited) = (names.key(&task), names.key(&prerequisite));
            emit(global, &view, || format!("{waiter} waits for {waited}"))
        }
        TaskCommand::Claim(args) => {
            let task = find_task(&conn, global, &args.key)?;
            let me = agent(&conn, global)?;
            let task = tasks.claim(&task.id, &me.id, args.lease)?;
            // `agent` may have just registered `me`, so reload names before printing it.
            let view = Names::load(&conn)?.detail(&tasks, &task)?;
            emit(global, &view, || {
                format!(
                    "{} claimed by {} for {}s",
                    view.summary.key, me.name, args.lease
                )
            })
        }
        TaskCommand::Done(r) => {
            let task = find_task(&conn, global, &r.key)?;
            let task = finish(&conn, global, &names, task)?;
            // `finish` may register the agent, so reload names before printing its name.
            let view = Names::load(&conn)?.detail(&tasks, &task)?;
            emit(global, &view, || format!("{} done", view.summary.key))
        }
    }
}

/// Marks `task` done. An active task is completed under its lease, which only the holding
/// agent (`--agent`) may do; any other task is set done directly, which is how a human
/// closes work or signs off a milestone.
fn finish(
    conn: &Connection,
    global: &GlobalArgs,
    names: &Names,
    task: Task,
) -> Result<Task, CliError> {
    let tasks = TaskRepository::new(conn);
    if task.status != TaskStatus::Active {
        let done = UpdateTask {
            title: None,
            description: None,
            acceptance_criteria: None,
            priority: None,
            is_milestone: None,
            status: Some(TaskStatus::Done),
            git_branch: None,
            git_worktree: None,
        };
        return Ok(tasks.update(&task.id, done)?);
    }
    let me = agent(conn, global)?;
    let Some(lease) = task.lease().filter(|lease| lease.agent_id == me.id) else {
        let holder = task
            .claimed_by
            .as_deref()
            .map_or("another agent", |id| names.agent(id));
        return Err(Error::Conflict(format!("{} is held by {holder}", names.key(&task))).into());
    };
    Ok(tasks.complete(lease)?)
}

fn print_list(global: &GlobalArgs, names: &Names, tasks: &[Task]) -> Result<(), CliError> {
    let views: Vec<TaskSummary> = tasks.iter().map(|t| names.summary(t)).collect();
    emit(global, &views, || {
        views
            .iter()
            .map(TaskSummary::line)
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// Project prefixes and agent names by ID, for printing keys and assignees.
struct Names {
    prefixes: HashMap<String, String>,
    agents: HashMap<String, String>,
}

impl Names {
    fn load(conn: &Connection) -> error::Result<Self> {
        let prefixes = ProjectRepository::new(conn)
            .list()?
            .into_iter()
            .map(|p| (p.id, p.prefix))
            .collect();
        let agents = AgentRepository::new(conn)
            .list()?
            .into_iter()
            .map(|a| (a.id, a.name))
            .collect();
        Ok(Self { prefixes, agents })
    }

    fn key(&self, task: &Task) -> String {
        task.display_id(&self.prefixes[&task.project_id])
    }

    fn agent<'a>(&'a self, id: &'a str) -> &'a str {
        self.agents.get(id).map_or(id, String::as_str)
    }

    fn summary(&self, task: &Task) -> TaskSummary {
        TaskSummary {
            key: self.key(task),
            title: task.title.clone(),
            status: task.status,
            priority: task.priority.label(),
            assignee: task
                .claimed_by
                .as_deref()
                .map(|id| self.agent(id).to_owned()),
            milestone: task.is_milestone,
        }
    }

    fn task_ref(&self, task: &Task) -> TaskLink {
        TaskLink {
            key: self.key(task),
            status: task.status,
        }
    }

    fn detail(&self, tasks: &TaskRepository, task: &Task) -> error::Result<TaskDetail> {
        let refs = |list: Vec<Task>| list.iter().map(|t| self.task_ref(t)).collect();
        Ok(TaskDetail {
            summary: self.summary(task),
            description: task.description.clone(),
            acceptance_criteria: task.acceptance_criteria.clone(),
            depends_on: refs(tasks.list_dependencies(&task.id)?),
            blocks: refs(tasks.list_dependents(&task.id)?),
            lease_expires_at: task
                .lease_expires_at
                .filter(|_| task.status == TaskStatus::Active),
        })
    }
}

/// One task in a list.
#[derive(Serialize)]
struct TaskSummary {
    key: String,
    title: String,
    status: TaskStatus,
    priority: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    assignee: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    milestone: bool,
}

impl TaskSummary {
    /// `PEG-24  todo       P1  ACP event listener  (claude@devbox)`
    fn line(&self) -> String {
        let mut line = format!(
            "{:<8} {:<9} {}  {}",
            self.key,
            self.status.as_str(),
            self.priority,
            self.title
        );
        if self.milestone {
            line.push_str("  [milestone]");
        }
        if let Some(name) = &self.assignee {
            line.push_str(&format!("  ({name})"));
        }
        line
    }
}

/// Another task named by a dependency edge.
#[derive(Serialize)]
struct TaskLink {
    key: String,
    status: TaskStatus,
}

/// Everything `show` prints about one task.
#[derive(Serialize)]
struct TaskDetail {
    #[serde(flatten)]
    summary: TaskSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    acceptance_criteria: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    depends_on: Vec<TaskLink>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    blocks: Vec<TaskLink>,
    /// Unix seconds when the current lease ends, while the task is active.
    #[serde(skip_serializing_if = "Option::is_none")]
    lease_expires_at: Option<i64>,
}

impl TaskDetail {
    /// The summary line, dependency lines, then the description and criteria, each
    /// omitted when empty.
    fn text(&self) -> String {
        let links = |list: &[TaskLink]| {
            list.iter()
                .map(|l| format!("{} ({})", l.key, l.status.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut out = vec![self.summary.line()];
        if !self.depends_on.is_empty() {
            out.push(format!("depends on: {}", links(&self.depends_on)));
        }
        if !self.blocks.is_empty() {
            out.push(format!("blocks: {}", links(&self.blocks)));
        }
        if let Some(description) = &self.description {
            out.push(String::new());
            out.push(description.clone());
        }
        if let Some(criteria) = &self.acceptance_criteria {
            out.push(String::new());
            out.push("Acceptance criteria:".to_owned());
            out.push(criteria.clone());
        }
        out.join("\n")
    }
}
