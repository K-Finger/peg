# Agent-Native Task Management — Specification

## Objective

A lightweight, self-hosted, terminal-first task management and orchestration system for humans and distributed AI agents.

## Core Differentiators

- **Token efficiency:** Predictable, minimal token overhead when agents interact with the system.
- **Zero external dependencies:** Single executable, embedded database, no external services or mandatory MCP integration.
- **Distributed orchestration:** Coordinate agents running across multiple independent machines.
- **Human-first planning:** Interactive TUI with Vim motions for managing projects, tasks and agents.
- **Agent agnostic:** Compatible with any agent capable of executing CLI commands.
- **Deterministic coordination:** No LLM required for scheduling, dependency resolution or task management.

## Functional Requirements

### 1. Task Management

- Projects, tasks, subtasks and milestones.
- Priorities, labels, descriptions and acceptance criteria.
- Task dependencies represented as a DAG.
- Automatic detection of blocked and actionable tasks.
- Comments, activity history and progress tracking.
- Git repository, branch and worktree associations.

### 2. Token-Efficient Agent Interface

- Minimal, predictable CLI output.
- Compact output by default; detailed output on request.
- Machine-readable JSON support.
- Selective field retrieval.
- Task-specific context retrieval.
- Incremental updates instead of repeatedly returning full task state.
- Pagination and output limits.
- No redundant instructions or metadata.

### 3. Distributed Agent Orchestration

- Register agents across multiple machines.
- Track agent availability, capabilities and active tasks.
- Atomic task claiming to prevent duplicate work.
- Dependency-aware task scheduling.
- Parallel execution of independent tasks.
- Agent-to-agent task delegation and handoffs.
- Heartbeats, task leases and disconnected-agent detection.
- Retry, cancellation and failure recovery.
- Configurable token budgets and execution limits.
- Human approval checkpoints.

### 4. Terminal User Interface

- Interactive Kanban taskboard.
- Vim-style navigation and customizable keybindings.
- Task creation, editing and assignment.
- Dependency visualization.
- Project and milestone planning.
- Live agent status and progress.
- Search, filtering and sorting.
- Token usage and execution history.
- Real-time updates from remote machines.
- Full functionality without a browser.

### 5. Networking

- Central authoritative task server.
- Local and remote CLI clients.
- Real-time event streaming.
- Authenticated human and agent connections.
- Automatic reconnection.
- Support for LANs and private networks such as Tailscale.

### 6. Persistence and Reliability

- Embedded SQLite database.
- Transactional task state transitions.
- Persistent event and activity history.
- Recovery after server or agent crashes.
- Database backup and export.
- Schema migrations.
- Concurrent human and agent access.

## Non-Functional Requirements

- Single executable distribution per supported platform.
- No mandatory external runtime dependencies.
- No mandatory cloud services.
- No LLM calls for core operations.
- Low idle CPU and memory consumption.
- Bounded and measurable agent-facing output.
- Linux, macOS and Windows support.
- Secure communication and access control.
- Extensible agent integrations.
- Fast startup and responsive terminal interaction.

## Proposed Technology Stack

| Component | Technology |
|---|---|
| Language | Rust |
| CLI | Clap |
| TUI | Ratatui |
| Storage | Embedded SQLite |
| Networking | Axum |
| Async runtime | Tokio |
| Event streaming | Server-Sent Events |

## Non-Goals

- Building an LLM inference engine.
- Replacing existing coding agents.
- Building a web application.
- Requiring proprietary APIs.
- Using AI for deterministic scheduling operations.
- Becoming a general-purpose enterprise project management platform.
