// `task.rs` implements `peg task ...`. Output names tasks by key and agents by name and
// shows `Task::board_status`, so a task reads as ready only when an agent can claim it.

use clap::{ArgGroup, Args, Subcommand};
use serde::Serialize;

use super::key::TaskKey;
use super::session::{Names, Session};
use super::{CliError, GlobalArgs};
use crate::error::{self, Error};
use crate::service::task::{TaskContext, TaskService};
use crate::task::model::{CreateTask, Priority, Task, TaskStatus, UpdateTask};
use crate::task::repository::DEFAULT_READY_LIMIT;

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
    /// Change a task's title, description, criteria, priority, or milestone flag.
    Edit(EditArgs),
    /// Set a task's status: ready, blocked, review, done, or canceled.
    Status(StatusArgs),
    /// Remove a dependency: `undepend PEG-2 PEG-1` means PEG-2 no longer waits for PEG-1.
    Undepend(DependArgs),
    /// Delete a task and its dependency edges.
    Delete(TaskRef),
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
#[command(group(ArgGroup::new("change").required(true).multiple(true)))]
pub struct EditArgs {
    pub key: TaskKey,
    /// New title.
    #[arg(long, group = "change")]
    pub title: Option<String>,
    /// New description; an empty string clears it.
    #[arg(long, short, group = "change")]
    pub description: Option<String>,
    /// New acceptance criteria; an empty string clears them.
    #[arg(long, group = "change")]
    pub criteria: Option<String>,
    /// New priority: p0-p3, or urgent, high, medium, low.
    #[arg(long, short, group = "change", value_parser = parse_priority)]
    pub priority: Option<Priority>,
    /// Make the task a milestone.
    #[arg(long, group = "change", conflicts_with = "no_milestone")]
    pub milestone: bool,
    /// Make the task an ordinary task again.
    #[arg(long, group = "change")]
    pub no_milestone: bool,
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    pub key: TaskKey,
    /// ready, blocked, review, done, or canceled. Only `claim` makes a task active.
    #[arg(value_parser = parse_status)]
    pub status: TaskStatus,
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

fn parse_status(s: &str) -> Result<TaskStatus, String> {
    match s.to_ascii_lowercase().as_str() {
        "ready" => Ok(TaskStatus::Ready),
        "blocked" => Ok(TaskStatus::Blocked),
        "review" | "in_review" => Ok(TaskStatus::InReview),
        "done" => Ok(TaskStatus::Done),
        "canceled" | "cancelled" => Ok(TaskStatus::Canceled),
        "active" => Err("only `peg task claim` makes a task active".to_owned()),
        _ => Err(format!(
            "invalid status '{s}': expected ready, blocked, review, done, or canceled"
        )),
    }
}

/// Maps an empty string to `Some(None)`, which clears an optional field.
fn clearable(value: Option<String>) -> Option<Option<String>> {
    value.map(|v| Some(v).filter(|v| !v.is_empty()))
}

pub fn run(global: &GlobalArgs, cmd: TaskCommand) -> Result<(), CliError> {
    let session = Session::open(global)?;
    let store = session.store();
    let tasks = store.tasks();
    let service = store.task_service();
    let mut names = Names::load(store)?;
    match cmd {
        TaskCommand::Create(args) => {
            let project = session.project()?;
            let prerequisites = args
                .depends_on
                .iter()
                .map(|key| session.task(key))
                .collect::<Result<Vec<_>, _>>()?;
            let prerequisite_ids: Vec<&str> = prerequisites.iter().map(|t| t.id.as_str()).collect();
            let input = CreateTask {
                id: None,
                project_id: project.id,
                parent_task_id: None,
                title: args.title,
                description: args.description,
                acceptance_criteria: args.criteria,
                priority: args.priority,
                is_milestone: args.milestone,
            };
            let task = service.create(input, &prerequisite_ids)?;
            let view = TaskSummary::with_status(&names, &task, task.board_status(&prerequisites));
            session.emit(&view, || view.key.clone())
        }
        TaskCommand::List => {
            let list = tasks.list_by_project(&session.project()?.id)?;
            print_list(&session, &service, &names, &list)
        }
        TaskCommand::Ready => {
            let ready = tasks.list_ready(&session.project()?.id, DEFAULT_READY_LIMIT)?;
            print_list(&session, &service, &names, &ready)
        }
        TaskCommand::Show(r) => {
            let task = session.task(&r.key)?;
            print_detail(&session, &service, &names, &task, TaskDetail::text)
        }
        TaskCommand::Depend(args) => {
            let task = session.task(&args.task)?;
            let prerequisite = session.task(&args.depends_on)?;
            tasks.add_dependency(&task.id, &prerequisite.id)?;
            let (waiter, waited) = (names.key(&task), names.key(&prerequisite));
            print_detail(&session, &service, &names, &task, |_| {
                format!("{waiter} waits for {waited}")
            })
        }
        TaskCommand::Claim(args) => {
            let task = session.task(&args.key)?;
            let me = session.agent()?;
            names.remember(&me);
            let task = tasks.claim(&task.id, &me.id, args.lease)?;
            print_detail(&session, &service, &names, &task, |view| {
                let key = &view.summary.key;
                format!("{key} claimed by {} for {}s", me.name, args.lease)
            })
        }
        TaskCommand::Done(r) => {
            let task = session.task(&r.key)?;
            let actor = session.known_agent()?;
            let actor = actor.as_ref().map(|agent| agent.id.as_str());
            let task = service
                .finish(&task.id, actor)
                .map_err(|e| name_holder(e, &names, &task))?;
            print_detail(&session, &service, &names, &task, |view| {
                format!("{} done", view.summary.key)
            })
        }
        TaskCommand::Edit(args) => {
            let task = session.task(&args.key)?;
            let task = tasks.update(
                &task.id,
                UpdateTask {
                    title: args.title,
                    description: clearable(args.description),
                    acceptance_criteria: clearable(args.criteria),
                    priority: args.priority,
                    is_milestone: (args.milestone || args.no_milestone).then_some(args.milestone),
                    ..Default::default()
                },
            )?;
            print_detail(&session, &service, &names, &task, |view| {
                view.summary.line()
            })
        }
        TaskCommand::Status(args) => {
            // A human may move any task, which ends an agent's lease; only `done` asks
            // for the holder.
            let task = session.task(&args.key)?;
            let update = UpdateTask {
                status: Some(args.status),
                ..Default::default()
            };
            let task = tasks.update(&task.id, update)?;
            print_detail(&session, &service, &names, &task, |view| {
                view.summary.line()
            })
        }
        TaskCommand::Undepend(args) => {
            let task = session.task(&args.task)?;
            let prerequisite = session.task(&args.depends_on)?;
            let (waiter, waited) = (names.key(&task), names.key(&prerequisite));
            if !tasks.remove_dependency(&task.id, &prerequisite.id)? {
                let msg = format!("{waiter} does not depend on {waited}");
                return Err(Error::NotFound(msg).into());
            }
            print_detail(&session, &service, &names, &task, |_| {
                format!("{waiter} no longer waits for {waited}")
            })
        }
        TaskCommand::Delete(r) => {
            let task = session.task(&r.key)?;
            let key = names.key(&task);
            if !tasks.delete(&task.id)? {
                return Err(Error::NotFound(format!("task {key}")).into());
            }
            session.emit(&serde_json::json!({ "deleted": key }), || {
                format!("{key} deleted")
            })
        }
    }
}

/// Rewrites a `HeldBy` error from finishing `task` to name the task key and holding agent.
fn name_holder(e: Error, names: &Names, task: &Task) -> Error {
    match e {
        Error::HeldBy { agent_id, .. } => Error::Conflict(format!(
            "{} is held by {}",
            names.key(task),
            names.agent(&agent_id)
        )),
        other => other,
    }
}

fn print_list(
    session: &Session,
    service: &TaskService,
    names: &Names,
    tasks: &[Task],
) -> Result<(), CliError> {
    let views = tasks
        .iter()
        .map(|t| TaskSummary::new(names, service, t))
        .collect::<error::Result<Vec<_>>>()?;
    session.emit(&views, || {
        views
            .iter()
            .map(TaskSummary::line)
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// Prints `task`'s details as JSON with `--json`, else as `text` renders them.
fn print_detail(
    session: &Session,
    tasks: &TaskService,
    names: &Names,
    task: &Task,
    text: impl FnOnce(&TaskDetail) -> String,
) -> Result<(), CliError> {
    let view = TaskDetail::load(names, tasks, tasks.context(task.clone())?)?;
    session.emit(&view, || text(&view))
}

/// `TaskSummary` is one task in a list.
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
    fn new(names: &Names, tasks: &TaskService, task: &Task) -> error::Result<Self> {
        Ok(Self::with_status(names, task, tasks.board_status(task)?))
    }

    fn with_status(names: &Names, task: &Task, status: TaskStatus) -> Self {
        Self {
            key: names.key(task),
            title: task.title.clone(),
            status,
            priority: task.priority.label(),
            assignee: names.assignee(task),
            milestone: task.is_milestone,
        }
    }

    /// Formats a list line: `PEG-24   ready     P1  ACP event listener  (claude@devbox)`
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

/// `TaskLink` is a task named by a dependency edge.
#[derive(Serialize)]
struct TaskLink {
    key: String,
    status: TaskStatus,
}

/// `TaskDetail` is everything `show` prints about one task.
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
    fn load(names: &Names, tasks: &TaskService, context: TaskContext) -> error::Result<Self> {
        let links = |list: &[Task]| -> error::Result<Vec<TaskLink>> {
            list.iter()
                .map(|t| {
                    Ok(TaskLink {
                        key: names.key(t),
                        status: tasks.board_status(t)?,
                    })
                })
                .collect()
        };
        let task = context.task;
        Ok(Self {
            summary: TaskSummary::with_status(names, &task, context.status),
            depends_on: links(&context.prerequisites)?,
            blocks: links(&context.dependents)?,
            lease_expires_at: task
                .lease_expires_at
                .filter(|_| task.status == TaskStatus::Active),
            description: task.description,
            acceptance_criteria: task.acceptance_criteria,
        })
    }

    /// Renders the summary, dependencies, description, and criteria, skipping empty parts.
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
