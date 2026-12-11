<div align="center">
  <h1>peg</h1>

  <p>
    A terminal task board that coding agents take work from.<br />Humans plan and approve tasks. Agents claim tasks, do the work, and submit it for review.
  </p>

[<img src="https://img.shields.io/crates/v/peg.svg?style=flat-square" alt="crates.io link">](https://crates.io/crates/peg)
[<img src="https://img.shields.io/github/actions/workflow/status/K-Finger/peg/ci.yml?branch=main&style=flat-square&label=CI" alt="CI status">](https://github.com/K-Finger/peg/actions/workflows/ci.yml)

</div>

<div align="center">
  <img src="example.png" alt="The peg board with tasks grouped by status, the selected task's details, and the project's activity."/>
</div>

## Table of contents <!-- omit in toc -->

- [Features](#features)
- [Installation](#installation)
  - [Cargo](#cargo)
- [Usage](#usage)
  - [Connect a repository](#connect-a-repository)
  - [Use the board](#use-the-board)
  - [Onboard a worker](#onboard-a-worker)
  - [Resume a session](#resume-a-session)
  - [Review a submission](#review-a-submission)
  - [Connect a remote worker](#connect-a-remote-worker)
- [Configuration](#configuration)
- [Contribution](#contribution)

## Features

Peg plans software work for humans and coding agents. It supports:

- A terminal board with panels for:
  - Tasks, grouped by status
  - The selected task's title, status, priority, assignee, description, dependencies, and acceptance criteria
  - The project's latest activity

  with search by ID or title, in-place editing, and mouse scrolling.

- Tasks with:
  - Priorities from P0 (urgent) to P3 (low)
  - Acceptance criteria
  - Dependencies, which block a task until the tasks it depends on are done
  - Milestones, which agents never claim

- [`peg work`](#onboard-a-worker), which gives a coding agent one task with:
  - Its acceptance criteria and review feedback
  - Commands to renew, release, block, or submit it
  - JSON output with `--json`

- Leases that expire after 15 minutes unless the worker renews them. Two workers never hold the same task.

- [Human review](#review-a-submission). A task is done only after `peg task approve`.

- [Remote workers](#connect-a-remote-worker) through `peg serve` and an SSH tunnel.

- And other stuff, like:
  - Editing a task in `$PEG_EDITOR`, `$VISUAL`, or `$EDITOR`
  - A committed `.peg.toml` that selects the project for every checkout
  - One SQLite database at `~/.peg/peg.db`

## Installation

### Cargo

Peg is not on crates.io yet. Install it with `cargo` using the repo as the source:

```bash
# Peg needs Rust 1.85 or newer.
rustup update stable

# Option 1 - Install using cargo with the repo as the source
cargo install --git https://github.com/K-Finger/peg --locked

# Option 2 - Manually clone the repo and install
git clone https://github.com/K-Finger/peg
cd peg
cargo install --path . --locked

# If you use another channel by default, you can specify
# the channel to use like so:
cargo +stable install --git https://github.com/K-Finger/peg --locked
```

Both options put the `peg` binary in `~/.cargo/bin`. Run `peg --version` to check that it is on your path.

`--locked` builds with the dependency versions in `Cargo.lock`. Without it, Cargo may pick newer versions that break the build.

## Usage

### Connect a repository

Run these in the repository your agents will work in:

```bash
peg init WEB
peg task create "Add a contact link" --criteria "The footer links to /contact on every page."
peg board
```

`peg init WEB` selects the `WEB` project or creates it. Plain `peg init` derives a prefix from the folder name. Commit the generated `.peg.toml` so other checkouts select the same project. Peg finds the file from subdirectories. `--project` and `PEG_PROJECT` override it.

### Use the board

Keys in the board,

| Key               | Action                                              |
|-------------------|-----------------------------------------------------|
| `1`, `2`, `3`     | Focuses the tasks, details, or activity panel.      |
| `n`               | Adds a task to Backlog.                             |
| `Enter`           | Opens a task, or edits the field under the cursor.  |
| `E`               | Edits the task in your editor.                      |
| `p` then `1`-`4`  | Sets the priority. `1` is urgent.                   |
| `s` then a letter | Sets the status.                                    |
| `d`               | Deletes a task after a confirmation.                |
| `/`               | Searches by ID or title.                            |
| `h` `j` `k` `l`   | Moves the cursor in the details panel.              |
| `Esc`             | Closes the open prompt, checklist, or edit.         |
| `q`               | Quits.                                              |

Enter on the title renames it in place. Enter on the description or criteria edits them. Tab switches between them, Ctrl+S saves, and Esc asks whether to save. Enter on `+ Add` under Depends on or Blocks opens a checklist of tasks to link. The checklist strikes through tasks that would create a cycle. Enter on a linked task jumps to it.

### Onboard a worker

Add the line printed by `peg init` to the project's agent guide:

```md
When asked to take a task from Peg, run `peg work` and follow the returned task brief.
```

Start a coding agent in that checkout and tell it "Take one task from Peg." `peg work` returns the task, its acceptance criteria, review feedback, lease expiry, and the commands for the assignment. With `--json`, it returns `null` when no task is ready.

The worker submits the change for review or reports a blocker. Code moves through Git as usual.

### Resume a session

```bash
peg work --session devbox-1
```

Peg returns the same assignment for the same session and project. Give each concurrent worker its own session. Peg picks the identity in this order:

1. `--session` or `PEG_WORK_SESSION`.
2. `--agent` or `PEG_AGENT`.
3. `CODEX_THREAD_ID`, when present.
4. A generated worker ID. Save the printed resume command, because a new call starts another worker.

The printed commands include the lease ID. If the lease expires or another worker takes the task, the old submit command fails with a conflict. Scripts that retry claims themselves use `peg agent next --request-id ID`.

### Review a submission

```bash
peg task show WEB-1
peg task approve WEB-1
```

Run these with `PEG_AGENT` unset. Check the submitted branch against the acceptance criteria. `peg task return WEB-1 "Describe the missing behavior"` sends the task back to Ready with that feedback. Approval marks the task done and unblocks the tasks that depend on it.

### Connect a remote worker

Run `peg serve` on the planning machine. On the worker machine, forward the port over SSH in one terminal:

```bash
ssh -N -L 18080:127.0.0.1:8080 planner@planning-host
```

Run the worker in another:

```bash
peg work --server 127.0.0.1:18080 --session devbox-2
```

Run the worker from a checkout with the committed `.peg.toml`. `PEG_SERVER` replaces `--server`. SSH provides authentication and encryption.

## Configuration

Environment variables,

| Variable           | Description                                              |
|--------------------|----------------------------------------------------------|
| `PEG_DB`           | Sets the database path. Defaults to `~/.peg/peg.db`.     |
| `PEG_PROJECT`      | Sets the default project, so `14` means `WEB-14`.        |
| `PEG_AGENT`        | Names the agent that claims and completes tasks.         |
| `PEG_WORK_SESSION` | Names the session `peg work` resumes.                    |
| `PEG_SERVER`       | Sets the server address for remote workers.              |
| `PEG_EDITOR`       | Sets the editor for `E`.                                 |

Without `PEG_EDITOR`, `E` uses `$VISUAL`, `$EDITOR`, the first of `nvim`, `vim`, `nano`, and `vi` on the path, then Git's `core.editor`.

## Contribution

Bug reports, feature requests, and PRs are welcome. The [commenting guide](docs/commenting.md) covers module headers, item docs, and inline comments. The [CLI guide](docs/cli-and-clap.md) traces a command from clap to the repository.

Check rustdoc links after editing documentation:

```powershell
$env:RUSTDOCFLAGS = '-D warnings'
cargo doc --locked --no-deps
cargo doc --locked --no-deps --document-private-items
```
