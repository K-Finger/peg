# peg — MVP Specification

Lightweight, terminal-first task management and orchestration for humans and AI agents.

## Objective

Build a functional, self-hosted task tracker that demonstrates three core differentiators:

- **Token efficiency:** Compact, predictable agent-facing output.
- **Distributed coordination:** Agents on separate machines can claim and complete tasks without duplicating work.
- **Terminal-first planning:** A responsive Kanban TUI with Vim motions.

Distribute peg as a single executable with an embedded database and no mandatory external runtime services or MCP integration.

## Scope

| Component | Requirements |
|---|---|
| Storage | Embedded SQLite, projects, tasks, dependencies |
| CLI | Create, list, show, update, claim and complete tasks |
| TUI | Kanban board, Vim motions, task editing and assignment |
| Networking | Central server, remote CLI clients |
| Coordination | Atomic task claiming, dependency resolution |
| Token efficiency | Compact default output, optional JSON |

## CLI Interface

```bash
peg serve
peg connect 192.168.1.100:8080

peg project create voyager
peg task create "Implement ACP listener"
peg task list
peg task show PEG-1
peg task depend PEG-2 PEG-1

peg task ready
peg task claim PEG-1
peg task done PEG-1

peg board
```

`peg task depend PEG-2 PEG-1` means PEG-2 depends on PEG-1. Ready tasks are unclaimed tasks whose dependencies are complete. Reject circular dependencies.

Agent-facing output should omit unnecessary formatting and metadata. For example:

```text
$ peg task ready
PEG-14 P1 Optimize allocator
PEG-15 P2 Add benchmarks

$ peg task claim PEG-14
OK
```

Provide optional JSON output for programmatic clients. Keep scheduling and task coordination deterministic, without additional LLM calls.

## TUI

```text
╭[1]-Tasks──────────────────────────────╮╭[2]-Task Details──────────────────╮
│ ▼ Review                              ││ #24  Ready              Unassigned │
│    #19   Worktree cleanup     codex   ││ ACP event listener                 │
│ ▼ In Progress                         ││                                    │
│    #8    Task scheduler  claude@devbox││ High Priority                      │
│ ▼ Ready                               ││                                    │
│    #24   ACP event listener           ││ Description                        │
│ ▼ Blocked                             ││ Consume and normalize ACP events.  │
│    #15   Integration tests  ← #8, #24 ││                                    │
│ ▼ Completed                           ││ Blocking                           │
│    #4    Storage layer                ││ #15   Integration tests            │
╰───────────────────────────────────────╯╰────────────────────────────────────╯
```

- [ ] Sections for Review, In Progress, Ready, Blocked and Completed, where Ready means claimable
- [ ] Vim-style navigation
- [ ] Task creation, editing and assignment
- [ ] Search and filtering
- [ ] Display assigned agents and remote task updates

## Technology Stack

| Component | Technology |
|---|---|
| Language | Rust |
| CLI | Clap |
| TUI | Ratatui |
| Storage | rusqlite with bundled SQLite |
| Network API | Axum |
| Async runtime | Tokio |

## Implementation Order

- [ ] Database schema and task CRUD
- [ ] CLI with compact output and optional JSON
- [ ] Dependency resolution and transactional task claiming
- [ ] Network server and remote clients
- [ ] TUI with Vim navigation
- [ ] Agent registration, heartbeats and expiring task leases

Use atomic database transactions to claim tasks. Leases allow abandoned tasks to be recovered; reject completion attempts from stale lease holders.

## Out of Scope

- Agent process execution
- Semantic search and embeddings
- MCP integration
- Sophisticated scheduling
- Automatic Git worktree management
- Advanced permissions
- Web application

Keep the initial API on a trusted private network; add authentication before wider use.

## Acceptance Criteria

- [ ] Run one peg server with an embedded SQLite database.
- [ ] Connect two agents from different machines to the same server.
- [ ] Create and manage tasks through the TUI.
- [ ] Prevent two agents from claiming the same task concurrently.
- [ ] Prevent agents from claiming tasks with incomplete dependencies.
- [ ] Complete a task remotely and see its updated state in the TUI.
- [ ] Persist tasks and assignments across server restarts.
- [ ] Recover abandoned tasks when leases expire.
- [ ] Use compact CLI output for agent interactions without additional LLM calls.

The MVP is successful when two Claude Code sessions on different machines can claim independent tasks from the same server without duplicating work, while a human creates, assigns and monitors those tasks through a terminal taskboard.
