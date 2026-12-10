//! `Fx` supplies the database and project shared by repository tests. `ManualClock` lets tests
//! set exact lease and heartbeat boundaries.

use std::sync::atomic::{AtomicI64, Ordering};

use peg::agent::model::{Agent, RegisterAgent};
use peg::agent::repository::AgentRepository;
use peg::db_context::DbContext;
use peg::project::model::{CreateProject, Project};
use peg::project::repository::ProjectRepository;
use peg::service::agent::AgentService;
use peg::service::task::TaskService;
use peg::task::model::{Actor, CreateTask, Lease, Priority, Task, TaskStatus, UpdateTask};
use peg::task::repository::TaskRepository;
use peg::time::Clock;
use rusqlite::Connection;

/// Fixed start time for every fixture clock (2023-11-14T22:13:20Z).
pub const T0: i64 = 1_700_000_000;

/// Lease length used by tests that do not exercise lease duration itself.
pub const LEASE: i64 = 30;

/// `ManualClock` is a `Clock` that only moves when a test sets or advances it.
/// It is `Sync` so threads in `concurrency` can share one instance.
pub struct ManualClock(AtomicI64);

impl ManualClock {
    /// Starts the fixture clock at `T0`.
    pub fn new() -> Self {
        Self(AtomicI64::new(T0))
    }

    pub fn set(&self, t: i64) {
        self.0.store(t, Ordering::SeqCst);
    }

    /// Moves the fixture clock by `secs` seconds.
    pub fn advance(&self, secs: i64) {
        self.0.fetch_add(secs, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Name of the human `Fx::tasks_as_user` acts as.
pub const USER: &str = "kieran";

/// `Fx` is the per-test fixture: an in-memory database with a `PEG` project created at `T0`.
pub struct Fx {
    pub conn: Connection,
    pub clock: ManualClock,
    pub project: Project,
    /// `Actor::User(USER)`, held here so repositories acting as it can borrow it.
    pub user: Actor,
}

impl Fx {
    /// Creates the fixture project in a fresh in-memory database.
    pub fn new() -> Self {
        Self::with_conn(peg::db::open_in_memory().unwrap())
    }

    /// Builds the fixture on an existing connection, such as a file database.
    pub fn with_conn(conn: Connection) -> Self {
        let clock = ManualClock::new();
        let project = ProjectRepository::with_clock(&conn, &clock)
            .create(new_project("PEG"))
            .unwrap();
        Self {
            conn,
            clock,
            project,
            user: Actor::User(USER.into()),
        }
    }

    pub fn projects(&self) -> ProjectRepository<'_> {
        ProjectRepository::with_clock(&self.conn, &self.clock)
    }

    pub fn agents(&self) -> AgentRepository<'_> {
        AgentRepository::with_clock(&self.conn, &self.clock)
    }

    /// Returns a task repository acting as `Actor::System`.
    pub fn tasks(&self) -> TaskRepository<'_> {
        TaskRepository::with_clock(&self.conn, &self.clock, &Actor::System)
    }

    /// Returns a task repository acting as `USER`, a human.
    pub fn tasks_as_user(&self) -> TaskRepository<'_> {
        TaskRepository::with_clock(&self.conn, &self.clock, &self.user)
    }

    /// Returns a database context acting as `Actor::System`.
    pub fn db_context(&self) -> DbContext<'_> {
        DbContext::with_clock(&self.conn, &self.clock, &Actor::System)
    }

    pub fn task_service(&self) -> TaskService<'_> {
        self.db_context().task_service()
    }

    pub fn agent_service(&self) -> AgentService<'_> {
        self.db_context().agent_service()
    }

    /// Creates a medium-priority top-level task in the `PEG` project.
    pub fn task(&self, title: &str) -> Task {
        self.task_with(title, |_| {})
    }

    /// Creates a task after `edit` customizes the default `CreateTask`.
    pub fn task_with(&self, title: &str, edit: impl FnOnce(&mut CreateTask)) -> Task {
        let mut input = new_task(&self.project.id, title);
        edit(&mut input);
        self.tasks().create(input).unwrap()
    }

    /// Registers an agent with no capabilities.
    pub fn agent(&self, name: &str) -> Agent {
        self.agents().register(new_agent(name, &[])).unwrap()
    }

    /// Creates a task and claims it for a new agent with a `LEASE`-second lease.
    pub fn claimed(&self, title: &str, agent: &str) -> Task {
        let agent = self.agent(agent);
        let task = self.task(title);
        self.tasks().claim(&task.id, &agent.id, LEASE).unwrap()
    }
}

/// Builds a project input with a lowercase name derived from its prefix.
pub fn new_project(prefix: &str) -> CreateProject {
    CreateProject {
        prefix: prefix.into(),
        name: prefix.to_lowercase(),
        description: None,
    }
}

/// Builds a medium-priority task input for the supplied project.
pub fn new_task(project_id: &str, title: &str) -> CreateTask {
    CreateTask {
        id: None,
        project_id: project_id.into(),
        parent_task_id: None,
        title: title.into(),
        description: None,
        acceptance_criteria: None,
        priority: Priority::Medium,
        is_milestone: false,
    }
}

/// Builds an agent registration for the fixture host with the given capabilities.
pub fn new_agent(name: &str, capabilities: &[&str]) -> RegisterAgent {
    RegisterAgent {
        name: name.into(),
        machine: "host".into(),
        token_budget: None,
        execution_limit: None,
        capabilities: capabilities.iter().map(|c| c.to_string()).collect(),
    }
}

/// Returns the lease recorded on `task`, for the lease calls that take one.
pub fn lease_of(task: &Task) -> Lease<'_> {
    task.lease().unwrap()
}

/// Returns a temporary directory and the path of a database file in it that does not
/// exist yet. Dropping the directory removes it and the file.
pub fn temp_db() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("peg.db").to_str().unwrap().to_owned();
    (dir, path)
}

/// Returns the IDs of `tasks` in order, for comparing query results.
pub fn ids(tasks: &[Task]) -> Vec<&str> {
    tasks.iter().map(|t| t.id.as_str()).collect()
}

/// Returns an `UpdateTask` that only changes the status.
pub fn status(status: TaskStatus) -> UpdateTask {
    UpdateTask {
        status: Some(status),
        ..Default::default()
    }
}
