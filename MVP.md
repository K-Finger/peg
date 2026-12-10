# Peg MVP specification

This specification defines the first release for contributors building and testing Peg. Humans plan projects in the terminal and agents claim ready tasks.

## Objective

Build a functional, self-hosted task tracker that demonstrates three core differentiators:

- Token efficiency. Compact, predictable agent-facing output.
- Distributed coordination. Agents on separate machines can claim and complete tasks without duplicating work.
- Terminal-first planning. A responsive Kanban TUI with Vim motions.

Distribute peg as a single executable with an embedded database and no mandatory external runtime services or MCP integration.

## Scope

The MVP covers these components.

| Component        | Requirements                                           |
|------------------|--------------------------------------------------------|
| Storage          | Embedded SQLite, projects, tasks, dependencies         |
| CLI              | Create, list, show, update, claim and complete tasks   |
| TUI              | Kanban board, Vim motions, task editing and assignment |
| Networking       | Central server, remote CLI clients                     |
| Coordination     | Atomic task claiming, dependency resolution            |
| Token efficiency | Compact default output, optional JSON                  |

## CLI Interface

The [worker and reviewer guide](README.md) shows how to create a project, claim a task, submit evidence and approve or return a change. Remote workers run the same commands through `peg connect`.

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

- [x] Sections for Review, In Progress, Ready, Blocked and Completed, where Ready means claimable
- [x] Vim-style navigation
- [ ] Task creation, editing and assignment
- [ ] Search and filtering
- [ ] Display assigned agents and remote task updates

## Technology stack

The current implementation uses these components.

| Component        | Technology                                                     |
|------------------|----------------------------------------------------------------|
| Language         | Rust                                                           |
| CLI              | Clap                                                           |
| TUI              | Ratatui                                                        |
| Storage          | rusqlite with bundled SQLite                                   |
| Worker transport | JSON over loopback TCP with SSH forwarding for remote machines |

## Implementation Order

- [x] Database schema and task CRUD
- [x] CLI with compact output and optional JSON
- [x] Dependency resolution and transactional task claiming
- [x] Worker listener and remote worker CLI
- [x] TUI with Vim navigation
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

The worker listener accepts loopback connections. Remote workers use an SSH tunnel.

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
