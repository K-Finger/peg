//! The `peg task` handler manages tasks and their dependencies. The worker CLI also uses its task
//! detail view for claim and handoff responses.

use std::collections::HashMap;

use clap::{ArgGroup, Args, Subcommand};
use serde::Serialize;
use serde_json::Value;

use super::key::TaskKey;
use super::session::{Names, Session};
use super::{CliError, GlobalArgs};
use crate::editor::{self, TaskText};
use crate::error::{self, Error};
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

/// [`TaskCommand`] selects a task operation for the local database.
#[derive(Debug, Subcommand)]
pub enum TaskCommand {
    /// Approve a submission and mark the task done.
    Approve(TaskRef),
    /// Return a submission to the ready queue with feedback.
    Return { key: TaskKey, feedback: String },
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
    /// Change a task's title, description, criteria, priority, or milestone flag. With no flags,
    /// open its title, description, and criteria in your editor.
    Edit(EditArgs),
    /// Set a task's status: backlog, ready, active, blocked, review, done, or canceled.
    Status(StatusArgs),
    /// Remove a dependency: `undepend PEG-2 PEG-1` means PEG-2 no longer waits for PEG-1.
    Undepend(DependArgs),
    /// Delete a task and its dependency edges.
    Delete(TaskRef),
    /// Show a task's activity history, oldest first.
    History(HistoryArgs),
}

/// `CreateArgs` describes a task and its initial prerequisites.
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

/// [`TaskRef`] accepts a full task key or a sequence number within the default project.
#[derive(Debug, Args)]
pub struct TaskRef {
    pub key: TaskKey,
}

/// `DependArgs` names the waiting task first and its prerequisite second.
#[derive(Debug, Args)]
pub struct DependArgs {
    /// The task that waits.
    pub task: TaskKey,
    /// The task it depends on.
    pub depends_on: TaskKey,
}

/// `EditArgs` selects the task fields to update. With none, `edit` opens the task in the
/// user's editor.
#[derive(Debug, Args)]
#[command(group(ArgGroup::new("change").multiple(true)))]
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

/// `StatusArgs` identifies a task and the status to assign.
#[derive(Debug, Args)]
pub struct StatusArgs {
    pub key: TaskKey,
    /// backlog, ready, active (in progress), blocked, review, done, or canceled. Setting active
    /// takes the task as a human, with no lease; agents use `claim`.
    #[arg(value_parser = parse_status)]
    pub status: TaskStatus,
}

/// `ClaimArgs` identifies a task and the requested lease duration in seconds.
#[derive(Debug, Args)]
pub struct ClaimArgs {
    pub key: TaskKey,
    /// Seconds until the lease expires unless renewed (at most 1800).
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_LEASE_SECS)]
    pub lease: i64,
}

/// `HistoryArgs` selects a task and limits the number of recent events to print.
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

/// Accepts a priority name or its equivalent label from `P0` through `P3`.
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

/// Parses a status a human may set, accepting `in_progress` as another name for active.
fn parse_status(s: &str) -> Result<TaskStatus, String> {
    match s.to_ascii_lowercase().as_str() {
        "backlog" => Ok(TaskStatus::Backlog),
        "ready" => Ok(TaskStatus::Ready),
        "active" | "in_progress" | "in-progress" | "progress" => Ok(TaskStatus::Active),
        "blocked" => Ok(TaskStatus::Blocked),
        "review" | "in_review" => Ok(TaskStatus::InReview),
        "done" => Ok(TaskStatus::Done),
        "canceled" | "cancelled" => Ok(TaskStatus::Canceled),
        _ => Err(format!(
            "invalid status '{s}': expected backlog, ready, active, blocked, review, done, or canceled"
        )),
    }
}

/// Maps an empty string to `Some(None)`, which clears an optional field.
fn clearable(value: Option<String>) -> Option<Option<String>> {
    value.map(|v| Some(v).filter(|v| !v.is_empty()))
}

/// Runs the selected task operation and formats errors using task keys and agent names.
pub fn run(global: &GlobalArgs, cmd: TaskCommand) -> Result<(), CliError> {
    let session = Session::open(global)?;
    let mut handler = Handler::new(&session)?;
    let result = match cmd {
        TaskCommand::Approve(r) => handler.review(&r.key, None),
        TaskCommand::Return { key, feedback } => handler.review(&key, Some(&feedback)),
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

/// [`Handler`] runs one `peg task` command. Each command is a method, sharing the session and
/// the names output uses.
struct Handler<'s> {
    session: &'s Session<'s>,
    tasks: TaskRepository<'s>,
    service: TaskService<'s>,
    names: Names,
}

impl<'s> Handler<'s> {
    /// Loads project prefixes and agent names for one command.
    fn new(session: &'s Session<'s>) -> Result<Self, CliError> {
        let db = session.db_context();
        Ok(Self {
            session,
            tasks: db.tasks(),
            service: db.task_service(),
            names: Names::load(db)?,
        })
    }

    /// Creates the task with all its requested prerequisites and prints its display key or JSON
    /// detail.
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

    /// Lists the selected project's tasks with their computed board status.
    fn list(&self) -> Result<(), CliError> {
        let list = self.tasks.list_by_project(&self.session.project()?.id)?;
        self.print_list(&list)
    }

    /// Lists ready tasks in claim order for the selected project.
    fn ready(&self) -> Result<(), CliError> {
        let project = self.session.project()?;
        let ready = self.tasks.list_ready(&project.id, DEFAULT_READY_LIMIT)?;
        self.print_list(&ready)
    }

    /// Prints the task, its dependency links, and its review notes.
    fn show(&self, key: &TaskKey) -> Result<(), CliError> {
        let task = self.session.task(key)?;
        self.print_detail(&task, TaskDetail::text)
    }

    /// Approves a submission or returns it with feedback from the human reviewer.
    fn review(&self, key: &TaskKey, feedback: Option<&str>) -> Result<(), CliError> {
        if self.session.global.agent.is_some() {
            return Err(
                Error::InvalidInput("human review requires an unset --agent".into()).into(),
            );
        }
        let task = self.session.task(key)?;
        let task = self.tasks.review(&task.id, feedback)?;
        self.print_detail(&task, |view| view.summary.line())
    }

    /// Adds the prerequisite to the waiting task and prints the updated dependency.
    fn depend(&self, args: &DependArgs) -> Result<(), CliError> {
        let task = self.session.task(&args.task)?;
        let prerequisite = self.session.task(&args.depends_on)?;
        self.tasks.add_dependency(&task.id, &prerequisite.id)?;
        let (waiter, waited) = (self.names.key(&task), self.names.key(&prerequisite));
        self.print_detail(&task, |_| format!("{waiter} waits for {waited}"))
    }

    /// Registers the worker if necessary and claims the specified task for its lease duration.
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

    /// Closes the task after checking ownership of any active lease.
    fn done(&self, key: &TaskKey) -> Result<(), CliError> {
        let task = self.session.task(key)?;
        let actor = self.session.known_agent()?;
        let actor = actor.as_ref().map(|agent| agent.id.as_str());
        let task = self.service.finish(&task.id, actor)?;
        self.print_detail(&task, |view| format!("{} done", view.summary.key))
    }

    /// Applies the supplied field changes and prints the updated task. With none, opens the
    /// task's text in the user's editor instead.
    fn edit(&self, args: EditArgs) -> Result<(), CliError> {
        let task = self.session.task(&args.key)?;
        let flags = args.title.is_some()
            || args.description.is_some()
            || args.criteria.is_some()
            || args.priority.is_some()
            || args.milestone
            || args.no_milestone;
        if !flags {
            return self.edit_in_editor(&task);
        }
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

    /// Opens the title, description, and criteria of `task` in the user's editor and saves
    /// what changed. A failed save keeps the edited file and names it.
    fn edit_in_editor(&self, task: &Task) -> Result<(), CliError> {
        let key = self.names.key(task);
        let started = TaskText::of(task);
        let Some(edited) = editor::edit(&key, &started)? else {
            println!("{key} unchanged");
            return Ok(());
        };
        match self.service.replace_text(&task.id, &started, &edited.text) {
            Ok(task) => {
                // The text is stored, so a leftover file would only be clutter.
                let _ = std::fs::remove_file(&edited.file);
                self.print_detail(&task, |view| view.summary.line())
            }
            Err(e) => Err(CliError::Unsaved {
                source: Box::new(self.explain(e.into())),
                file: edited.file,
            }),
        }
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

    /// Removes the prerequisite or reports that the edge does not exist.
    fn undepend(&self, args: &DependArgs) -> Result<(), CliError> {
        let task = self.session.task(&args.task)?;
        let prerequisite = self.session.task(&args.depends_on)?;
        let (waiter, waited) = (self.names.key(&task), self.names.key(&prerequisite));
        if !self.tasks.remove_dependency(&task.id, &prerequisite.id)? {
            let msg = format!("{waiter} does not depend on {waited}");
            return Err(Error::NotFound(msg.into()).into());
        }
        self.print_detail(&task, |_| format!("{waiter} no longer waits for {waited}"))
    }

    /// Deletes the task by key and prints its key on success.
    fn delete(&self, key: &TaskKey) -> Result<(), CliError> {
        let task = self.session.task(key)?;
        let key = self.names.key(&task);
        if !self.tasks.delete(&task.id)? {
            return Err(Error::NotFound(format!("task {key}").into()).into());
        }
        let view = serde_json::json!({ "deleted": key });
        self.session.emit(&view, || format!("{key} deleted"))
    }

    /// Prints the most recent task events in chronological order.
    fn history(&self, args: &HistoryArgs) -> Result<(), CliError> {
        let task = self.session.task(&args.key)?;
        let events = self.tasks.history(&task.id, args.limit)?;
        // Dependency events name their prerequisite by ID; load them all in one query.
        let linked: Vec<&str> = events
            .iter()
            .filter_map(|event| event.detail.as_ref()?.get("depends_on")?.as_str())
            .collect();
        let linked = self.tasks.find_by_ids(&linked)?;
        let entries: Vec<HistoryEntry> = events
            .into_iter()
            .map(|event| HistoryEntry::new(&self.names, &linked, event))
            .collect();
        self.session.emit(&entries, || {
            entries
                .iter()
                .map(HistoryEntry::line)
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    /// Rewrites an error to name tasks by key, agents by name, and projects by prefix.
    fn explain(&self, e: CliError) -> CliError {
        match e {
            CliError::Peg(e) => self.names.explain(e, &self.tasks).into(),
            other => other,
        }
    }

    /// Prints task summaries with dependency-aware status and assignee names.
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

/// [`TaskSummary`] is one task in a list.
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
    /// Builds a task summary using the supplied board status and resolved display names.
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

/// [`TaskLink`] is a task named by a dependency edge.
#[derive(Serialize)]
struct TaskLink {
    key: String,
    status: BoardStatus,
}

/// [`TaskDetail`] is everything `show` prints about one task.
#[derive(Serialize)]
pub(super) struct TaskDetail {
    #[serde(skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notes: Vec<crate::task::review::Note>,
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
    /// Loads dependency statuses and review notes for the CLI detail view.
    pub(super) fn load(
        names: &Names,
        tasks: &TaskService,
        context: TaskContext,
    ) -> error::Result<Self> {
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
            notes: tasks.notes(&task.id)?,
            summary: TaskSummary::with_status(names, &task, context.status),
            branch: task.git_branch,
            worktree: task.git_worktree,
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
        for note in &self.notes {
            out.push(format!("{}: {}", note.author, note.body));
        }
        if let Some(branch) = &self.branch {
            out.push(format!("Branch: {branch}"));
        }
        if let Some(path) = &self.worktree {
            out.push(format!("Worktree: {path}"));
        }
        out.join("\n")
    }
}

/// [`HistoryEntry`] is one event `history` prints and the board's Activity panel lists. Its
/// `detail` names tasks by key, agents by name, and priorities by label, as the rest of the
/// CLI output does.
#[derive(Serialize)]
pub(super) struct HistoryEntry {
    /// Unix timestamp of the event, in seconds.
    pub(super) at: i64,
    pub(super) actor: String,
    event: EventType,
    detail: Value,
}

impl HistoryEntry {
    /// Builds the entry for `event`, naming a prerequisite by its key in `linked`.
    pub(super) fn new(names: &Names, linked: &HashMap<String, Task>, event: TaskEvent) -> Self {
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
                let key = linked
                    .get(id)
                    .map_or_else(|| id.to_owned(), |task| names.key(task));
                fields.insert("depends_on".into(), key.into());
            }
            if let Some(Value::String(id)) = fields.remove("agent_id") {
                fields.insert("agent".into(), names.agent(&id).into());
            }
        }
        Self {
            at: event.created_at,
            actor: event.actor,
            event: event.event_type,
            detail,
        }
    }

    /// Formats a history line: `2026-12-09 14:03  kieran     priority P2 -> P0`
    fn line(&self) -> String {
        format!(
            "{}  {:<10} {}",
            time::format_utc(self.at),
            self.actor,
            self.summary()
        )
    }

    /// Describes what happened, such as `priority P2 -> P0`.
    pub(super) fn summary(&self) -> String {
        let field = |name: &str| match &self.detail[name] {
            Value::String(s) => s.clone(),
            Value::Null => "none".to_owned(),
            other => other.to_string(),
        };
        match self.event {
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
            EventType::TaskCompleted => "done".to_owned(),
            EventType::LeaseExpired => format!("lease expired ({})", field("agent")),
            EventType::DependencyAdded => format!("depends on {}", field("depends_on")),
            EventType::DependencyRemoved => {
                format!("no longer depends on {}", field("depends_on"))
            }
            EventType::TaskDeleted => format!("deleted {}", self.detail["title"]),
            other => other.as_str().to_owned(),
        }
    }
}
