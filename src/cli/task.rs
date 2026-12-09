// `task.rs` implements `peg task ...`. Output names tasks by key and agents by name, errors
// included, and shows `BoardStatus`, so a task reads as ready only when an agent can claim it.

use clap::{ArgGroup, Args, Subcommand};
use serde::Serialize;
use serde_json::Value;

use super::key::TaskKey;
use super::session::{Names, Session};
use super::{CliError, GlobalArgs};
use crate::error::{self, Conflict, Error};
use crate::service::task::{TaskContext, TaskService};
use crate::task::model::{
    BoardStatus, CreateTask, EventType, Priority, Task, TaskEvent, TaskStatus, UpdateTask,
};
use crate::task::repository::{DEFAULT_READY_LIMIT, TaskRepository};
use crate::time;

/// Lease length when `claim` is not given `--lease`, in seconds.
const DEFAULT_LEASE_SECS: i64 = 15 * 60;

/// Events `history` shows when not given `--limit`.
const DEFAULT_HISTORY_LIMIT: u32 = 20;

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
    /// Show a task's activity history, oldest first.
    History(HistoryArgs),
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

#[derive(Debug, Args)]
pub struct HistoryArgs {
    pub key: TaskKey,
    /// Show only the latest N events.
    #[arg(
        long,
        short = 'n',
        value_name = "N",
        default_value_t = DEFAULT_HISTORY_LIMIT,
        value_parser = clap::value_parser!(u32).range(1..),
    )]
    pub limit: u32,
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
    let mut handler = Handler::new(&session)?;
    let result = match cmd {
        TaskCommand::Create(args) => handler.create(args),
        TaskCommand::List => handler.list(),
        TaskCommand::Ready => handler.ready(),
        TaskCommand::Show(r) => handler.show(&r.key),
        TaskCommand::Depend(args) => handler.depend(&args),
        TaskCommand::Claim(args) => handler.claim(&args),
        TaskCommand::Done(r) => handler.done(&r.key),
        TaskCommand::Edit(args) => handler.edit(args),
        TaskCommand::Status(args) => handler.status(&args),
        TaskCommand::Undepend(args) => handler.undepend(&args),
        TaskCommand::Delete(r) => handler.delete(&r.key),
        TaskCommand::History(args) => handler.history(&args),
    };
    result.map_err(|e| handler.explain(e))
}

/// `Handler` runs one `peg task` command. Each command is a method, sharing the session and
/// the names output uses.
struct Handler<'s> {
    session: &'s Session<'s>,
    tasks: TaskRepository<'s>,
    service: TaskService<'s>,
    names: Names,
}

impl<'s> Handler<'s> {
    fn new(session: &'s Session<'s>) -> Result<Self, CliError> {
        let store = session.store();
        Ok(Self {
            session,
            tasks: store.tasks(),
            service: store.task_service(),
            names: Names::load(store)?,
        })
    }

    fn create(&self, args: CreateArgs) -> Result<(), CliError> {
        let project = self.session.project()?;
        let prerequisites = args
            .depends_on
            .iter()
            .map(|key| self.session.task(key))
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
        let task = self.service.create(input, &prerequisite_ids)?;
        let status = task.board_status(&prerequisites);
        let view = TaskSummary::with_status(&self.names, &task, status);
        self.session.emit(&view, || view.key.clone())
    }

    fn list(&self) -> Result<(), CliError> {
        let list = self.tasks.list_by_project(&self.session.project()?.id)?;
        self.print_list(&list)
    }

    fn ready(&self) -> Result<(), CliError> {
        let project = self.session.project()?;
        let ready = self.tasks.list_ready(&project.id, DEFAULT_READY_LIMIT)?;
        self.print_list(&ready)
    }

    fn show(&self, key: &TaskKey) -> Result<(), CliError> {
        let task = self.session.task(key)?;
        self.print_detail(&task, TaskDetail::text)
    }

    fn depend(&self, args: &DependArgs) -> Result<(), CliError> {
        let task = self.session.task(&args.task)?;
        let prerequisite = self.session.task(&args.depends_on)?;
        self.tasks.add_dependency(&task.id, &prerequisite.id)?;
        let (waiter, waited) = (self.names.key(&task), self.names.key(&prerequisite));
        self.print_detail(&task, |_| format!("{waiter} waits for {waited}"))
    }

    fn claim(&mut self, args: &ClaimArgs) -> Result<(), CliError> {
        let task = self.session.task(&args.key)?;
        let me = self.session.agent()?;
        self.names.remember(&me);
        let task = self.tasks.claim(&task.id, &me.id, args.lease)?;
        self.print_detail(&task, |view| {
            let key = &view.summary.key;
            format!("{key} claimed by {} for {}s", me.name, args.lease)
        })
    }

    fn done(&self, key: &TaskKey) -> Result<(), CliError> {
        let task = self.session.task(key)?;
        let actor = self.session.known_agent()?;
        let actor = actor.as_ref().map(|agent| agent.id.as_str());
        let task = self.service.finish(&task.id, actor)?;
        self.print_detail(&task, |view| format!("{} done", view.summary.key))
    }

    fn edit(&self, args: EditArgs) -> Result<(), CliError> {
        let task = self.session.task(&args.key)?;
        let update = UpdateTask {
            title: args.title,
            description: clearable(args.description),
            acceptance_criteria: clearable(args.criteria),
            priority: args.priority,
            is_milestone: (args.milestone || args.no_milestone).then_some(args.milestone),
            ..Default::default()
        };
        let task = self.tasks.update(&task.id, update)?;
        self.print_detail(&task, |view| view.summary.line())
    }

    /// Sets a status as a human, who may move any task and so end an agent's lease. Only
    /// `done` asks for the holder.
    fn status(&self, args: &StatusArgs) -> Result<(), CliError> {
        let task = self.session.task(&args.key)?;
        let update = UpdateTask {
            status: Some(args.status),
            ..Default::default()
        };
        let task = self.tasks.update(&task.id, update)?;
        self.print_detail(&task, |view| view.summary.line())
    }

    fn undepend(&self, args: &DependArgs) -> Result<(), CliError> {
        let task = self.session.task(&args.task)?;
        let prerequisite = self.session.task(&args.depends_on)?;
        let (waiter, waited) = (self.names.key(&task), self.names.key(&prerequisite));
        if !self.tasks.remove_dependency(&task.id, &prerequisite.id)? {
            let msg = format!("{waiter} does not depend on {waited}");
            return Err(Error::NotFound(msg).into());
        }
        self.print_detail(&task, |_| format!("{waiter} no longer waits for {waited}"))
    }

    fn delete(&self, key: &TaskKey) -> Result<(), CliError> {
        let task = self.session.task(key)?;
        let key = self.names.key(&task);
        if !self.tasks.delete(&task.id)? {
            return Err(Error::NotFound(format!("task {key}")).into());
        }
        let view = serde_json::json!({ "deleted": key });
        self.session.emit(&view, || format!("{key} deleted"))
    }

    fn history(&self, args: &HistoryArgs) -> Result<(), CliError> {
        let task = self.session.task(&args.key)?;
        let entries = self
            .tasks
            .history(&task.id, args.limit)?
            .into_iter()
            .map(|event| HistoryEntry::new(&self.names, &self.tasks, event))
            .collect::<error::Result<Vec<_>>>()?;
        self.session.emit(&entries, || {
            entries
                .iter()
                .map(HistoryEntry::line)
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    /// Rewrites an error that names a task by database ID to name it by key, and the agent
    /// holding it by name.
    fn explain(&self, e: CliError) -> CliError {
        let reason = match e {
            CliError::Peg(Error::Conflict(Conflict {
                task_id: Some(id),
                reason,
            })) => format!("{} {reason}", self.task_key(&id)),
            CliError::Peg(Error::HeldBy { task_id, agent_id }) => format!(
                "{} is held by {}",
                self.task_key(&task_id),
                self.names.agent(&agent_id)
            ),
            other => return other,
        };
        Error::Conflict(reason.into()).into()
    }

    /// Returns the key of task `id`, or `id` when the task cannot be loaded.
    fn task_key(&self, id: &str) -> String {
        self.tasks
            .find_by_id(id)
            .map_or_else(|_| id.to_owned(), |task| self.names.key(&task))
    }

    fn print_list(&self, tasks: &[Task]) -> Result<(), CliError> {
        let statuses = self.service.board_statuses(tasks)?;
        let views: Vec<TaskSummary> = tasks
            .iter()
            .zip(statuses)
            .map(|(task, status)| TaskSummary::with_status(&self.names, task, status))
            .collect();
        self.session.emit(&views, || {
            views
                .iter()
                .map(TaskSummary::line)
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    /// Prints `task`'s details as JSON with `--json`, else as `text` renders them.
    fn print_detail(
        &self,
        task: &Task,
        text: impl FnOnce(&TaskDetail) -> String,
    ) -> Result<(), CliError> {
        let context = self.service.context(task.clone())?;
        let view = TaskDetail::load(&self.names, &self.service, context)?;
        self.session.emit(&view, || text(&view))
    }
}

/// `TaskSummary` is one task in a list.
#[derive(Serialize)]
struct TaskSummary {
    key: String,
    title: String,
    status: BoardStatus,
    priority: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    assignee: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    milestone: bool,
}

impl TaskSummary {
    fn with_status(names: &Names, task: &Task, status: BoardStatus) -> Self {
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
    status: BoardStatus,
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
            let statuses = tasks.board_statuses(list)?;
            Ok(list
                .iter()
                .zip(statuses)
                .map(|(t, status)| TaskLink {
                    key: names.key(t),
                    status,
                })
                .collect())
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

/// `HistoryEntry` is one event `history` prints. Its `detail` names tasks by key, agents by
/// name, and priorities by label, as the rest of the CLI output does.
#[derive(Serialize)]
struct HistoryEntry {
    at: i64,
    actor: String,
    event: EventType,
    detail: Value,
}

impl HistoryEntry {
    fn new(names: &Names, tasks: &TaskRepository, event: TaskEvent) -> error::Result<Self> {
        let mut detail = event.detail.unwrap_or(Value::Null);
        if let Some(fields) = detail.as_object_mut() {
            if matches!(
                event.event_type,
                EventType::TaskCreated | EventType::PriorityChanged
            ) {
                for field in ["priority", "from", "to"] {
                    let priority = fields.get(field).and_then(Value::as_i64);
                    if let Some(priority) = priority.and_then(Priority::from_i64) {
                        fields.insert(field.into(), priority.label().into());
                    }
                }
            }
            if let Some(id) = fields.get("depends_on").and_then(Value::as_str) {
                // A deleted prerequisite has no key left, so its ID stands in.
                let key = match tasks.find_by_id(id) {
                    Ok(task) => names.key(&task),
                    Err(Error::NotFound(_)) => id.to_owned(),
                    Err(e) => return Err(e),
                };
                fields.insert("depends_on".into(), key.into());
            }
            if let Some(Value::String(id)) = fields.remove("agent_id") {
                fields.insert("agent".into(), names.agent(&id).into());
            }
        }
        Ok(Self {
            at: event.created_at,
            actor: event.actor,
            event: event.event_type,
            detail,
        })
    }

    /// Formats a history line: `2026-12-09 14:03  kieran     priority P2 -> P0`
    fn line(&self) -> String {
        let field = |name: &str| match &self.detail[name] {
            Value::String(s) => s.clone(),
            Value::Null => "none".to_owned(),
            other => other.to_string(),
        };
        let what = match self.event {
            EventType::TaskCreated => {
                let milestone = if self.detail["is_milestone"] == true {
                    "  [milestone]"
                } else {
                    ""
                };
                let title = &self.detail["title"];
                format!("created {title} {}{milestone}", field("priority"))
            }
            EventType::TaskUpdated => {
                let fields = self.detail.as_object().into_iter().flat_map(|f| f.keys());
                format!("edited {}", fields.cloned().collect::<Vec<_>>().join(", "))
            }
            EventType::StatusChanged => format!("status {} -> {}", field("from"), field("to")),
            EventType::PriorityChanged => {
                format!("priority {} -> {}", field("from"), field("to"))
            }
            EventType::TaskClaimed => match self.detail["expires_at"].as_i64() {
                Some(expires_at) => format!("claimed for {}s", expires_at - self.at),
                None => "claimed".to_owned(),
            },
            EventType::TaskReleased => "released".to_owned(),
            EventType::TaskCompleted => "completed".to_owned(),
            EventType::LeaseExpired => format!("lease expired ({})", field("agent")),
            EventType::DependencyAdded => format!("waits for {}", field("depends_on")),
            EventType::DependencyRemoved => {
                format!("no longer waits for {}", field("depends_on"))
            }
            other => other.as_str().to_owned(),
        };
        format!("{}  {:<10} {what}", time::format_utc(self.at), self.actor)
    }
}
