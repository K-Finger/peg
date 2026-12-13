-- `db::open` applies this SQLite schema to each Peg database.
-- The repositories use these tables to store projects, tasks, leases, and history.
--
-- Conventions:
--   - Primary keys are UUIDv7 TEXT, generated client-side. The time-ordered prefix keeps
--     B-tree inserts local.
--   - Exceptions: events.id is INTEGER PRIMARY KEY (see events), and capabilities uses
--     name as its key because it is a small lookup table.
--   - Timestamps are Unix epoch seconds (INTEGER), avoiding timezones and string parsing.
--   - Text enums use CHECK constraints because SQLite has no enum type.
--   - The query-plan tests check index use for repository reads.

-- `db::open` sets connection pragmas on every open. `IF NOT EXISTS` creates missing schema
-- objects and preserves existing table definitions.
PRAGMA busy_timeout = 5000;          -- wait 5s on lock contention; set first so journal_mode waits too
PRAGMA journal_mode = WAL;           -- concurrent reads during writes
PRAGMA foreign_keys = ON;            -- enforce referential integrity
PRAGMA synchronous = FULL;           -- fsync the WAL on every commit; see below
PRAGMA cache_size = -8000;           -- 8MB page cache (negative = KB)
PRAGMA wal_autocheckpoint = 1000;    -- checkpoint every 1000 pages


-------------------------------------------------------------------------------
-- projects
--
-- Top-level grouping. Each project's short prefix forms task display IDs (e.g. PEG-14).
-- Task creation increments `next_sequence` atomically instead of scanning
-- MAX(sequence_number).
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS projects (
    id              TEXT    PRIMARY KEY,            -- UUIDv7
    prefix          TEXT    NOT NULL UNIQUE,
    name            TEXT    NOT NULL,
    description     TEXT,
    next_sequence   INTEGER NOT NULL DEFAULT 1,    -- next task sequence number to assign
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);


-------------------------------------------------------------------------------
-- agents
--
-- Each registered worker has a unique name. `AgentRepository::mark_stale_offline` compares
-- the last heartbeat with a caller-supplied threshold.
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS agents (
    id                TEXT    PRIMARY KEY,          -- UUIDv7
    name              TEXT    NOT NULL UNIQUE,
    machine           TEXT    NOT NULL,             -- hostname or identifier of the agent's machine
    token_budget      INTEGER,                      -- max tokens per task, nullable = unlimited
    execution_limit   INTEGER,                      -- max seconds per task, nullable = unlimited
    status            TEXT    NOT NULL DEFAULT 'online'
                      CHECK (status IN ('online', 'offline')),
    last_heartbeat_at INTEGER NOT NULL,
    created_at        INTEGER NOT NULL
);

-- Heartbeat expiry scan: agents whose last heartbeat is older than a threshold.
CREATE INDEX IF NOT EXISTS idx_agents_heartbeat ON agents (status, last_heartbeat_at);


-------------------------------------------------------------------------------
-- capabilities
--
-- Capability names in use, such as "rust" or "deploy". Registration adds unknown names,
-- so this table records names and does not restrict them.
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS capabilities (
    name TEXT PRIMARY KEY                          -- e.g. "rust", "deploy"
);


-------------------------------------------------------------------------------
-- agent_capabilities
--
-- Many-to-many join between agents and capabilities. The FK keeps every link pointing
-- at a listed name.
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS agent_capabilities (
    agent_id        TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    capability_name TEXT NOT NULL REFERENCES capabilities (name) ON DELETE CASCADE,

    PRIMARY KEY (agent_id, capability_name)
);

-- Reverse lookup: "which agents have this capability?" for task routing.
CREATE INDEX IF NOT EXISTS idx_agent_caps_capability ON agent_capabilities (capability_name, agent_id);


-------------------------------------------------------------------------------
-- tasks
--
-- Core work unit. Each task has a project-unique sequence number. Its display ID is the
-- project prefix plus that number (e.g. PEG-14).
--
-- A lease is a time-limited claim on a task. If the agent crashes or disconnects, the
-- lease expires and recovery returns the task to ready for another agent. A completion
-- after expiry is rejected. Three columns implement leasing:
--   claimed_by        the agent holding the lease
--   lease_id          unique per claim, so a previous holder cannot complete the task
--   lease_expires_at  epoch second when the lease becomes invalid
--
-- TaskRepository::claim checks the claim rules (src/task/rules.rs) and sets the lease in
-- one BEGIN IMMEDIATE transaction, so no writer can change the task in between. A rejected
-- claim names the first rule broken: a milestone, already claimed, not ready, or an
-- unfinished prerequisite.
--
-- `TaskRepository::complete` checks the agent, lease ID, and expiry under the write lock.
--
-- A lease is valid while now < lease_expires_at and recoverable once
-- lease_expires_at <= now, so it is always either completable or recoverable. All lease
-- timestamps come from the server clock.
--
-- A human takes a task by setting it active directly. That task has no lease, so recovery
-- never returns it to ready; it stays active until someone changes its status.
--
-- parent_task_id is NULL for top-level tasks. is_milestone marks a human sign-off
-- checkpoint: agents never claim it, so its dependents wait until a human marks it done.
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS tasks (
    id                  TEXT    PRIMARY KEY,            -- UUIDv7
    project_id          TEXT    NOT NULL REFERENCES projects (id),
    sequence_number     INTEGER NOT NULL,               -- project-scoped sequential ID
    parent_task_id      TEXT    REFERENCES tasks (id),  -- NULL = top-level task
    title               TEXT    NOT NULL,
    description         TEXT,
    acceptance_criteria TEXT,
    status              TEXT    NOT NULL DEFAULT 'ready'
                        CHECK (status IN ('backlog', 'ready', 'active', 'in_review', 'blocked', 'done', 'canceled')),
    priority            INTEGER NOT NULL DEFAULT 2      -- 0 = urgent, 1 = high, 2 = medium, 3 = low
                        CHECK (priority BETWEEN 0 AND 3),
    is_milestone        INTEGER NOT NULL DEFAULT 0      -- boolean: 1 = milestone
                        CHECK (is_milestone IN (0, 1)),
    claimed_by          TEXT    REFERENCES agents (id) ON DELETE SET NULL,
    lease_id            TEXT,                            -- UUIDv7 per claim, rejects stale completions
    lease_expires_at    INTEGER,                         -- epoch seconds; NULL = not claimed
    git_branch          TEXT,                            -- associated branch name
    git_worktree        TEXT,                            -- associated worktree path
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    completed_at        INTEGER,

    UNIQUE (project_id, sequence_number),
    -- An active task has either an agent's lease or, when a human took it, no lease at all;
    -- done records when it finished; nothing else has either. Done and in_review keep
    -- claimed_by as a record of who did the work.
    CHECK (CASE status
        WHEN 'active' THEN completed_at IS NULL AND (
            (claimed_by IS NOT NULL AND lease_id IS NOT NULL AND lease_expires_at IS NOT NULL)
            OR (lease_id IS NULL AND lease_expires_at IS NULL))
        WHEN 'done' THEN lease_expires_at IS NULL AND completed_at IS NOT NULL
        ELSE lease_expires_at IS NULL AND completed_at IS NULL
    END)
);

-- Board view: a project's tasks by status, then priority. Serves `peg task list`,
-- `peg board`, and the TUI kanban columns.
CREATE INDEX IF NOT EXISTS idx_tasks_board ON tasks (project_id, status, priority, created_at);

-- Milestone sign-off list: a project's ready milestones by priority. Milestones are few,
-- so this partial index never walks unstarted tasks and other tasks never touch it.
CREATE INDEX IF NOT EXISTS idx_tasks_milestones ON tasks (project_id, status, priority, created_at)
    WHERE is_milestone = 1;

-- Subtask listing, and the FOREIGN KEY check on parent_task_id when a task is deleted,
-- which otherwise scans the whole table.
CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks (parent_task_id, priority, created_at)
    WHERE parent_task_id IS NOT NULL;

-- Agent workload, and the FOREIGN KEY check on claimed_by when an agent is deleted.
-- Done tasks keep claimed_by, so status lets "tasks this agent holds now" skip every
-- task the agent ever finished.
CREATE INDEX IF NOT EXISTS idx_tasks_claimed_by ON tasks (claimed_by, status)
    WHERE claimed_by IS NOT NULL;

-- claim_next's retry lookup by client-supplied lease ID, whatever the task's status now.
CREATE INDEX IF NOT EXISTS idx_tasks_lease_id ON tasks (lease_id)
    WHERE lease_id IS NOT NULL;

-- Lease expiry scan for recovery. Partial: only active tasks with a lease.
CREATE INDEX IF NOT EXISTS idx_tasks_lease_expiry ON tasks (lease_expires_at)
    WHERE status = 'active' AND lease_expires_at IS NOT NULL;


-------------------------------------------------------------------------------
-- task_dependencies
--
-- DAG edges: task_id depends on depends_on_id. "PEG-2 depends on PEG-1" means PEG-2
-- cannot start until PEG-1 is done. SQLite cannot enforce acyclicity, so the application
-- rejects cycles with a graph search before inserting.
--
-- Both directions are indexed:
--   - Forward (task_id): "what does this task depend on?"
--   - Reverse (depends_on_id): "what tasks are blocked by this one?"
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS task_dependencies (
    id              TEXT    PRIMARY KEY,            -- UUIDv7
    task_id         TEXT    NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    depends_on_id   TEXT    NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    created_at      INTEGER NOT NULL,

    UNIQUE (task_id, depends_on_id),
    CHECK (task_id != depends_on_id)               -- prevent self-dependency
);

-- Forward lookups use the implicit index behind UNIQUE(task_id, depends_on_id).

-- Reverse: "which tasks does completing this one unblock?", checked on completion.
CREATE INDEX IF NOT EXISTS idx_deps_reverse ON task_dependencies (depends_on_id, task_id);


-------------------------------------------------------------------------------
-- labels
--
-- Project-scoped labels, kept separate from tasks so names are reused consistently
-- within a project.
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS labels (
    id          TEXT    PRIMARY KEY,                -- UUIDv7
    project_id  TEXT    NOT NULL REFERENCES projects (id),
    name        TEXT    NOT NULL,
    color       TEXT,                               -- hex color string (e.g. "#ff5733"), nullable

    UNIQUE (project_id, name)
);


-------------------------------------------------------------------------------
-- task_labels
--
-- Many-to-many join between tasks and labels. The composite PK prevents duplicates.
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS task_labels (
    task_id  TEXT NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    label_id TEXT NOT NULL REFERENCES labels (id) ON DELETE CASCADE,

    PRIMARY KEY (task_id, label_id)
);

-- Reverse lookup: "which tasks have this label?" for filtering.
CREATE INDEX IF NOT EXISTS idx_task_labels_label ON task_labels (label_id, task_id);


-------------------------------------------------------------------------------
-- comments
--
-- Reviewers and workers append notes to a task in posting order. The text in `author`
-- preserves the name of a worker or human reviewer.
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS comments (
    id          TEXT    PRIMARY KEY,                -- UUIDv7
    task_id     TEXT    NOT NULL REFERENCES tasks (id) ON DELETE CASCADE,
    author      TEXT    NOT NULL,                   -- agent name or human identifier
    body        TEXT    NOT NULL,
    created_at  INTEGER NOT NULL
);

-- Task comment timeline: ordered comments for `peg task show`.
CREATE INDEX IF NOT EXISTS idx_comments_task ON comments (task_id, created_at);


-------------------------------------------------------------------------------
-- events
--
-- `TaskRepository` writes each event in the transaction that changes the task.
-- `peg task history` reads events in insertion order using the integer primary key.
--
-- `actor` names who acted, as of the event: an agent's name, a human user name, or
-- 'system' for server work such as lease recovery. It is text so it outlives a deleted
-- agent. `agent_id` links the acting agent while it exists.
--
-- `detail` is a JSON object with event-specific fields, for example:
--   {"from": "ready", "to": "blocked"}
--   {"lease_id": "019abc...", "expires_at": 1702000000}
--   {"comment_id": "019abc..."}
--
-- task_id is NULL for project-level events such as project_created, and for task_deleted
-- because the task row is gone. ON DELETE SET NULL keeps a deleted task's events in the
-- project feed. An event cannot outlive its project, so deleting the project cascades.
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS events (
    id          INTEGER PRIMARY KEY AUTOINCREMENT, -- monotonic event ID, never reused
    project_id  TEXT    NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    task_id     TEXT    REFERENCES tasks (id) ON DELETE SET NULL,
    agent_id    TEXT    REFERENCES agents (id) ON DELETE SET NULL,
    actor      TEXT    NOT NULL,                  -- agent name, user name, or 'system'
    event_type  TEXT    NOT NULL
                CHECK (event_type IN (
                    'task_created', 'task_updated', 'task_deleted',
                    'status_changed', 'priority_changed',
                    'task_claimed', 'task_released', 'task_completed', 'lease_expired',
                    'dependency_added', 'dependency_removed',
                    'comment_added', 'label_added', 'label_removed',
                    'agent_registered', 'agent_heartbeat', 'agent_offline',
                    'project_created', 'project_updated'
                )),
    detail      TEXT,                              -- JSON object with event-specific payload
    created_at  INTEGER NOT NULL
);

-- Task activity timeline: one task's events in id order, which the index's implicit rowid
-- suffix provides. Also serves the ON DELETE SET NULL action on task_id.
CREATE INDEX IF NOT EXISTS idx_events_task ON events (task_id)
    WHERE task_id IS NOT NULL;

-- Serves the ON DELETE SET NULL action on agent_id. Without it, deleting an agent scans
-- the whole event log while holding the write lock.
CREATE INDEX IF NOT EXISTS idx_events_agent ON events (agent_id)
    WHERE agent_id IS NOT NULL;

-- The project index supports reading events after a saved ID, reading a project's latest
-- events for the board, and deleting a project's events.
CREATE INDEX IF NOT EXISTS idx_events_stream ON events (project_id, id);

-- Look up a claim retry after its lease has been cleared from the task.
CREATE INDEX IF NOT EXISTS idx_events_claim_request
    ON events (agent_id, json_extract(detail, '$.lease_id')) WHERE event_type = 'task_claimed';


-------------------------------------------------------------------------------
-- Popular queries and their index coverage
-------------------------------------------------------------------------------
--
-- Repositories own the SQL. An entry naming a function points at its statement, whose
-- index use tests/peg/query_plan.rs checks. Entries showing SQL have no function yet and
-- record what their index serves.
--
-- 1. Board view (peg board / TUI kanban)
--    TaskRepository::list_by_project
--    Covered by: idx_tasks_board
--
-- 2. Ready tasks (peg task ready)
--    TaskRepository::list_ready
--    Reads ready tasks in claim order and stops once enough pass the claim rules.
--    Covered by: idx_tasks_board (equality on project_id and status yields index order);
--    UNIQUE(task_id, depends_on_id) and the tasks PK for each candidate's prerequisites
--
-- 3. Task lookup by display ID (peg task show PEG-14)
--    TaskRepository::find_by_display_id
--    Covered by: projects.prefix UNIQUE + tasks(project_id, sequence_number) UNIQUE
--
-- 4. Atomic claim (peg task claim PEG-14)
--    TaskRepository::claim
--    PK lookups in one write transaction: load the task and its prerequisites, check
--    the claim rules, then set the lease.
--
-- 5. Lease expiry recovery (repository operation)
--    TaskRepository::recover_expired_leases
--    Covered by: idx_tasks_lease_expiry
--
-- 6. Stale agent detection (repository operation)
--    AgentRepository::mark_stale_offline
--    Covered by: idx_agents_heartbeat
--
-- 7. Dependency unblocking (after task completion)
--    TaskRepository::list_dependents
--    Covered by: idx_deps_reverse
--
-- 8. Task activity history (peg task history PEG-14)
--    TaskRepository::history
--    Covered by: idx_events_task (equality on task_id yields id order)
--
-- 9. Proposed event stream for remote clients
--    SELECT * FROM events WHERE project_id = ? AND id > ? ORDER BY id
--    Covered by: idx_events_stream
--
--    The board's Activity panel reads the same index backwards for the latest events:
--    TaskRepository::project_history
--
-- 10. Agent workload (which tasks does agent X hold now?)
--     SELECT * FROM tasks WHERE claimed_by = ? AND status = 'active'
--     `AgentRepository::delete` checks for an active lease with `idx_tasks_claimed_by`.
--
-- 11. Subtask listing (expand a parent task)
--     TaskRepository::list_subtasks
--     Covered by: idx_tasks_parent
--
-- 12. Filter by label
--     SELECT t.* FROM tasks t
--     JOIN task_labels tl ON tl.task_id = t.id
--     WHERE tl.label_id = ?
--     Covered by: idx_task_labels_label
--
-- 13. Milestones awaiting sign-off (human review queue)
--     TaskRepository::list_awaiting_sign_off
--     Covered by: idx_tasks_milestones


-------------------------------------------------------------------------------
-- Optimization notes
-------------------------------------------------------------------------------
--
-- WAL mode: lets the server, TUI, and CLI read while another connection writes.
-- Without WAL, readers block writers.
--
-- synchronous = FULL: each commit fsyncs the WAL before returning. NORMAL survives
-- application crashes but can lose the last commits on power loss or an OS crash. A lost
-- claim lets a second agent claim the same task, so both do the work and the first
-- agent's completion is rejected. Peg uses FULL to keep an acknowledged claim durable.
--
-- UUIDv7 TEXT PK: new rows append near the end of the B-tree. 36-byte TEXT is larger
-- than INTEGER but needs no distributed ID coordination, which lets callers generate IDs before issuing a write.
--
-- INTEGER PK on events: monotonic IDs are the natural SSE cursor and avoid TEXT
-- comparisons on the highest-volume table.
--
-- Partial indexes: idx_tasks_lease_expiry, idx_tasks_claimed_by, idx_tasks_milestones,
-- idx_events_agent, and idx_tasks_parent index only relevant rows, reducing index size
-- and write amplification on status transitions.
--
-- Atomic claiming: the claim rules run in Rust, so a claim checks then writes inside
-- BEGIN IMMEDIATE. Taking the write lock up front serializes claims across connections
-- and processes.
--
-- Sequence generation: the transaction that inserts a task also increments
-- projects.next_sequence, avoiding MAX() scans and races between concurrent inserts.
--
-- Future extensions:
--   - Task templates: add a `template_id` FK column to tasks.
--   - Recurring tasks: add a `recurrence_rule` TEXT column (iCal RRULE).
--   - Time tracking: add `started_at` timestamp and compute duration from events.
--   - Webhooks: add a `webhooks` table with URL, event filter, and retry state.
--   - Authentication: add a `tokens` table with hashed API keys and scopes.
--   - Multiple assignees: extract claimed_by into a task_assignments table.
