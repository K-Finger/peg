-- peg schema
-- SQLite 3.35+ required (RETURNING)
--
-- Conventions:
--   - Primary keys are UUIDv7 stored as TEXT (36 chars). Time-ordered prefix
--     preserves B-tree locality. Generated client-side for offline/distributed use.
--   - Exception: events.id is INTEGER PRIMARY KEY (autoincrement). Append-only,
--     never generated client-side, and monotonic IDs simplify SSE cursor tracking.
--   - Exception: capabilities uses name as PK (small lookup table, no synthetic ID needed).
--   - All timestamps are Unix epoch seconds (INTEGER). Avoids timezone
--     ambiguity and string parsing. Application converts for display.
--   - Text enums use CHECK constraints. SQLite has no native enum type.
--   - Every table that agents or the TUI query directly has a covering
--     index for its hottest access pattern.

-- `db::open` runs this whole file on every connection. Pragmas other than journal_mode
-- are per-connection, and IF NOT EXISTS makes the DDL a no-op on an existing database.
-- Bump SCHEMA_VERSION in src/db.rs with every change to the tables or indexes below.
PRAGMA busy_timeout = 5000;          -- wait 5s on lock contention; set first so journal_mode waits too
PRAGMA journal_mode = WAL;           -- concurrent reads during writes
PRAGMA foreign_keys = ON;            -- enforce referential integrity
PRAGMA synchronous = FULL;           -- fsync the WAL on every commit; see below
PRAGMA cache_size = -8000;           -- 8MB page cache (negative = KB)
PRAGMA wal_autocheckpoint = 1000;    -- checkpoint every 1000 pages


-------------------------------------------------------------------------------
-- projects
--
-- Top-level grouping. Each project owns a task namespace with a short prefix
-- used to generate human-readable task IDs (e.g. PEG-14).
-- `next_sequence` is atomically incremented when creating tasks to avoid
-- scanning for MAX(sequence_number).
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
-- Registered agents across machines. Each agent has a unique name and reports
-- heartbeats. The server marks agents offline when heartbeats stop arriving.
-- Agent capabilities are normalized into the capabilities and
-- agent_capabilities tables for query filtering.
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

-- Heartbeat expiry scan: find agents whose last heartbeat is older than threshold.
CREATE INDEX IF NOT EXISTS idx_agents_heartbeat ON agents (status, last_heartbeat_at);


-------------------------------------------------------------------------------
-- capabilities
--
-- Capability names that agents have registered. Registration adds any name it
-- does not know yet, so this table lists the names in use and does not restrict
-- them. Examples: "rust", "python", "code-review", "deploy".
-- Uses name as PK — small lookup table, no need for synthetic IDs.
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS capabilities (
    name TEXT PRIMARY KEY                          -- e.g. "rust", "deploy"
);


-------------------------------------------------------------------------------
-- agent_capabilities
--
-- Many-to-many join between agents and capabilities.
-- FK to capabilities keeps every link pointing at a listed name.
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
-- Core work unit. Belongs to a project with a unique sequence number.
-- Display ID is prefix plus sequence number. For example PEG-14.
--
-- A lease is a time-limited lock on a task. When an agent claims a task it
-- receives a lease with an expiration time. The agent must complete the task
-- before the lease expires. If the agent crashes or disconnects the lease
-- eventually expires and the server returns the task to todo so another
-- agent can pick it up. If the original agent tries to complete the task
-- after its lease has expired the completion is rejected.
--
-- Three columns implement leasing:
--
-- `claimed_by` records which agent holds the lease.
--
-- `lease_id` is a unique identifier for the claim so the server can
-- distinguish the current lease holder from a previous one. 
--
-- `lease_expires_at` is the epoch second when the lease becomes invalid.
--
-- Claiming a task checks the claim rules (src/task/rules.rs) and sets the
-- lease in one BEGIN IMMEDIATE transaction (TaskRepository::claim), so no other
-- writer can change the task between the check and the claim. A rejected claim
-- names the first rule the task breaks: a milestone, already claimed, not in
-- todo status, or waiting on an unfinished prerequisite.
--
-- Completing a task requires a valid lease (TaskRepository::complete). The
-- UPDATE checks that the calling agent holds the task, the lease_id matches
-- and the lease has not expired.
--
-- A lease is valid while now < lease_expires_at. Recovery reclaims it once
-- lease_expires_at <= now, so no instant exists where a lease is neither
-- completable nor recoverable. All lease timestamps come from the server clock.
--
-- parent_task_id is null for top-level tasks. is_milestone marks a task as
-- a human sign-off checkpoint: agents never claim it, so tasks that depend on
-- it wait until a human marks it done.
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS tasks (
    id                  TEXT    PRIMARY KEY,            -- UUIDv7
    project_id          TEXT    NOT NULL REFERENCES projects (id),
    sequence_number     INTEGER NOT NULL,               -- project-scoped sequential ID
    parent_task_id      TEXT    REFERENCES tasks (id),  -- NULL = top-level task
    title               TEXT    NOT NULL,
    description         TEXT,
    acceptance_criteria TEXT,
    status              TEXT    NOT NULL DEFAULT 'todo'
                        CHECK (status IN ('todo', 'active', 'in_review', 'blocked', 'done', 'canceled')),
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

    UNIQUE (project_id, sequence_number)
);

-- Board view: tasks grouped by status within a project, ordered by priority.
-- Covers `peg task list`, `peg board`, and the TUI kanban columns.
CREATE INDEX IF NOT EXISTS idx_tasks_board ON tasks (project_id, status, priority, created_at);

-- Milestone sign-off list: a project's todo milestones in priority order.
-- Partial index: milestones are few, so the list never walks every todo task
-- and other tasks never touch this index.
CREATE INDEX IF NOT EXISTS idx_tasks_milestones ON tasks (project_id, status, priority, created_at)
    WHERE is_milestone = 1;

-- Subtask listing and the FOREIGN KEY check on parent_task_id when a task is
-- deleted. Without it every task delete scans the whole table.
CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks (parent_task_id, priority, created_at)
    WHERE parent_task_id IS NOT NULL;

-- Agent workload and the FOREIGN KEY check on claimed_by when an agent is deleted.
-- status follows claimed_by so "the tasks this agent holds now" reads only its
-- active tasks. A done task keeps claimed_by, so without status that lookup
-- walks every task the agent ever finished.
CREATE INDEX IF NOT EXISTS idx_tasks_claimed_by ON tasks (claimed_by, status)
    WHERE claimed_by IS NOT NULL;

-- Lease expiry scan: find active tasks with expired leases for recovery.
-- Partial index: only active tasks with active leases.
CREATE INDEX IF NOT EXISTS idx_tasks_lease_expiry ON tasks (lease_expires_at)
    WHERE status = 'active' AND lease_expires_at IS NOT NULL;


-------------------------------------------------------------------------------
-- task_dependencies
--
-- DAG edges. task_id depends on depends_on_id.
-- "PEG-2 depends on PEG-1" means PEG-2 cannot start until PEG-1 is done.
--
-- Circular dependency detection is enforced at the application layer via
-- DFS/BFS before inserting. SQLite cannot enforce DAG constraints natively.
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

-- Forward lookup is covered by the UNIQUE(task_id, depends_on_id) constraint,
-- which SQLite enforces with an implicit index on the same columns.

-- Reverse: "what tasks does completing this one unblock?"
-- Used when a task completes to notify/check dependents.
CREATE INDEX IF NOT EXISTS idx_deps_reverse ON task_dependencies (depends_on_id, task_id);


-------------------------------------------------------------------------------
-- labels
--
-- Project-scoped labels for categorization. Kept separate from tasks
-- to allow reuse and consistent naming within a project.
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
-- Many-to-many join between tasks and labels.
-- Composite PK prevents duplicate assignments.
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
-- Threaded comments on tasks. `author` is a free-text identifier
-- (agent name or human username) rather than a foreign key because humans
-- don't have rows in the agents table.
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
-- Append-only audit log of all state transitions. Drives:
--   - Activity history in the TUI
--   - SSE streaming to remote clients
--   - Token usage tracking (detail JSON can include token counts)
--
-- Uses INTEGER PK instead of UUIDv7. This table is append-only, never
-- generated client-side, and monotonic IDs enable efficient SSE cursor
-- tracking: "give me events WHERE id > last_seen".
--
-- `detail` is a JSON object with event-type-specific fields.
-- Examples:
--   {"from": "todo", "to": "doing"}
--   {"lease_id": "019abc...", "expires_at": 1702000000}
--   {"tokens_used": 1500}
--
-- task_id is nullable for project-level events (e.g. project created).
-------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS events (
    id          INTEGER PRIMARY KEY AUTOINCREMENT, -- monotonic SSE cursor, never reused
    project_id  TEXT    NOT NULL REFERENCES projects (id),
    task_id     TEXT    REFERENCES tasks (id) ON DELETE SET NULL,
    agent_id    TEXT    REFERENCES agents (id) ON DELETE SET NULL,
    event_type  TEXT    NOT NULL
                CHECK (event_type IN (
                    'task_created', 'task_updated', 'task_claimed',
                    'task_released', 'task_completed', 'task_canceled',
                    'task_blocked', 'task_review_requested',
                    'dependency_added', 'dependency_removed',
                    'comment_added', 'label_added', 'label_removed',
                    'agent_registered', 'agent_heartbeat', 'agent_offline',
                    'lease_expired', 'project_created', 'project_updated'
                )),
    detail      TEXT,                              -- JSON object with event-specific payload
    created_at  INTEGER NOT NULL
);

-- Task activity timeline: ordered events for a specific task.
CREATE INDEX IF NOT EXISTS idx_events_task ON events (task_id, created_at)
    WHERE task_id IS NOT NULL;

-- FOREIGN KEY action on agent_id (ON DELETE SET NULL). Without it, deleting an
-- agent scans the whole event log while holding the write lock.
CREATE INDEX IF NOT EXISTS idx_events_agent ON events (agent_id)
    WHERE agent_id IS NOT NULL;

-- Project activity feed is covered by idx_events_stream below. The table is
-- append-only so id and created_at are monotonically co-ordered — queries can
-- ORDER BY id instead of created_at and use the same index.

-- SSE cursor and project activity feed: clients resume from last-seen event ID.
-- (project_id, id) lets the server stream only events for the connected project.
CREATE INDEX IF NOT EXISTS idx_events_stream ON events (project_id, id);


-------------------------------------------------------------------------------
-- Popular queries and their index coverage
-------------------------------------------------------------------------------
--
-- The repositories own the SQL. Where a repository function runs a query, its
-- entry names the function and the statement lives there, checked for index
-- use by tests/peg/query_plan.rs. Entries that still show SQL have no function
-- yet and record what their index is for.
--
-- 1. Board view (peg board / TUI kanban)
--    TaskRepository::list_by_project
--    Covered by: idx_tasks_board
--
-- 2. Ready tasks (peg task ready)
--    TaskRepository::list_ready
--    Reads todo tasks in claim order and stops once enough pass the claim rules.
--    Covered by: idx_tasks_board (equality on project_id and status gives index order), UNIQUE(task_id, depends_on_id) + tasks PK (each candidate's prerequisites)
--
-- 3. Task lookup by display ID (peg task show PEG-14)
--    TaskRepository::find_by_display_id
--    Covered by: projects.prefix UNIQUE + tasks(project_id, sequence_number) UNIQUE
--
-- 4. Atomic claim (peg task claim PEG-14)
--    TaskRepository::claim
--    Uses PK lookups inside one write transaction: load the task and its prerequisites,
--    check the claim rules, then set the lease.
--
-- 5. Lease expiry recovery (server background job)
--    TaskRepository::recover_expired_leases
--    Covered by: idx_tasks_lease_expiry
--
-- 6. Stale agent detection (server background job)
--    AgentRepository::mark_stale_offline
--    Covered by: idx_agents_heartbeat
--
-- 7. Dependency unblocking (after task completion)
--    TaskRepository::list_dependents
--    Covered by: idx_deps_reverse
--
-- 8. Task activity history (peg task show PEG-14, activity section)
--    SELECT * FROM events WHERE task_id = ? ORDER BY created_at
--    Covered by: idx_events_task
--
-- 9. SSE streaming (remote client sync)
--    SELECT * FROM events WHERE project_id = ? AND id > ? ORDER BY id
--    Covered by: idx_events_stream
--
-- 10. Agent workload (which tasks does agent X hold now?)
--     SELECT * FROM tasks WHERE claimed_by = ? AND status = 'active'
--     Covered by: idx_tasks_claimed_by. TaskRepository::claim_next finds the lease
--     it is retrying this way, and AgentRepository::delete checks for a held lease.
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
-- WAL mode: Required for concurrent read/write access from the server,
-- TUI, and CLI clients. Without WAL, readers block writers.
--
-- synchronous = FULL: Every commit fsyncs the WAL before it returns. NORMAL
-- survives application crashes but can lose the last commits on power loss or
-- an OS crash. A lost claim lets a second agent claim the same task, so both do
-- the work and the first agent's completion is rejected. Claims and completions
-- are a few writes per second at most, so durability is worth the fsync.
--
-- UUIDv7 as TEXT PK: Time-ordered prefix preserves B-tree insert locality
-- (new rows append near the end). 36-byte TEXT is larger than INTEGER but
-- eliminates distributed ID coordination. Acceptable trade-off for a task
-- tracker that won't reach millions of rows.
--
-- INTEGER PK on events: Exception to the UUID rule. Append-only table,
-- never generated client-side, and monotonic IDs are the natural SSE cursor.
-- Avoids TEXT comparison overhead on the highest-volume table.
--
-- Partial indexes: idx_tasks_lease_expiry, idx_tasks_claimed_by, idx_tasks_milestones,
-- idx_events_agent, and idx_tasks_parent use WHERE clauses to index only relevant rows.
-- Reduces index size and write amplification for status transitions.
--
-- Atomic claiming: the claim rules are Rust, so a claim is check-then-write
-- inside BEGIN IMMEDIATE. Taking the write lock up front serializes claims
-- across connections and processes.
--
-- Sequence generation: projects.next_sequence is incremented in the same
-- transaction that inserts the task. Avoids MAX() scans and serialization
-- issues under concurrent inserts.
--
-- Event streaming: idx_events_stream on (project_id, id) allows SSE clients
-- to resume from their last-seen event ID without scanning the full table.
-- The monotonically increasing PK acts as a natural cursor.
--
-- Future extensions:
--   - Task templates: add a `template_id` FK column to tasks.
--   - Recurring tasks: add a `recurrence_rule` TEXT column (iCal RRULE).
--   - Time tracking: add `started_at` timestamp and compute duration from events.
--   - Webhooks: add a `webhooks` table with URL, event filter, and retry state.
--   - Authentication: add a `tokens` table with hashed API keys and scopes.
--   - Multiple assignees: extract claimed_by into a task_assignments table.
