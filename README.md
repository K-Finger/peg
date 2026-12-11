<div align="center">
  <h1>peg</h1>

  <p>
    A terminal project board that coding agents can take work from.<br />Humans plan the tasks, agents claim and submit them, and a human approves each change.
  </p>

[<img src="https://img.shields.io/crates/v/peg.svg?style=flat-square" alt="crates.io link">](https://crates.io/crates/peg)
[<img src="https://img.shields.io/github/actions/workflow/status/K-Finger/peg/ci.yml?branch=main&style=flat-square&label=CI" alt="CI status">](https://github.com/K-Finger/peg/actions/workflows/ci.yml)

</div>

<div align="center">
  <img src="example.png" alt="The peg board, showing tasks grouped by status beside the selected task's details and the project's recent activity."/>
</div>

## Table of contents <!-- omit in toc -->

- [Features](#features)
- [Installation](#installation)
- [Usage](#usage)
  - [Connect a repository](#connect-a-repository)
  - [The board](#the-board)
  - [Onboard a worker](#onboard-a-worker)
  - [Resume a session](#resume-a-session)
  - [Review a submission](#review-a-submission)
  - [Connect a remote worker](#connect-a-remote-worker)
- [Configuration](#configuration)
- [Contribution](#contribution)

## Features

- A Kanban board in the terminal, with tasks grouped by status, a details panel, and the project's latest activity.
- Tasks with descriptions, acceptance criteria, priorities, and dependencies. A task waits until the tasks it depends on are done.
- Milestones, which are sign-off checkpoints that agents never claim.
- `peg work`, which hands a coding agent one task with everything it needs to do it, and the commands to submit it or ask for help.
- Leases, so two workers never take the same task, and a worker that disappears gives its task back.
- Human review. Nothing counts as done until someone approves it.
- Remote workers over SSH, with `peg serve` on the planning machine.
- One SQLite file holds everything.

## Installation

Peg builds from source with Cargo:

```bash
git clone https://github.com/K-Finger/peg
cd peg
cargo install --path . --locked
```

## Usage

### Connect a repository

In the repository your agents will work in, run:

```bash
peg init WEB
peg task create "Add a contact link" --criteria "The footer links to /contact on every page."
peg board
```

`peg init WEB` selects the `WEB` project, or creates it. Plain `peg init` makes a prefix from the folder name. Commit the generated `.peg.toml` so other checkouts use the same project. Peg finds the file from subdirectories, and an explicit `--project` or `PEG_PROJECT` wins over it.

### The board

| Key | Action |
| --- | --- |
| `1`, `2`, `3` | Focus the tasks, details, or activity panel |
| `n` | New task in Backlog |
| `Enter` | Open a task, or edit what's under the cursor in details |
| `E` | Edit the title, description, and criteria in your editor |
| `p` then `1`-`4` | Set priority (1 is urgent) |
| `s` then a letter | Change status |
| `d` | Delete a task |
| `/` | Search by ID or title |
| `h` `j` `k` `l` | Move around the details panel |
| `Esc` | Back out of whatever is open |
| `q` | Quit |

In the details panel, Enter on the title renames it in place. Enter on the description or criteria edits them: Tab switches between them, Ctrl+S saves, and Esc asks whether to save. Enter on `+ Add` under Depends on or Blocks opens a checklist of tasks to link. Tasks that would make a loop are struck through with `↺`. Enter on a linked task jumps to it. The mouse wheel scrolls whichever panel it's over.

### Onboard a worker

Put the line printed by `peg init` in the project's agent guide:

> When asked to take a task from Peg, run `peg work` and follow the returned task brief.

Then start a coding agent in that checkout and tell it "Take one task from Peg." It gets the task, its acceptance criteria, any review feedback, and the commands to renew, release, block, or submit it. `peg work --json` gives the same as JSON, and `null` when there's nothing to do.

Submitting sends the work to review. Code still moves through Git as usual.

### Resume a session

```bash
peg work --session devbox-1
```

Calling it again with the same session gives back the same task. Use a different session for each worker running at once. Peg picks the identity in this order:

1. `--session` or `PEG_WORK_SESSION`
2. `--agent` or `PEG_AGENT`
3. `CODEX_THREAD_ID`, when present
4. A generated worker ID. Save the printed resume command, since a fresh call starts a new worker.

If a lease expires or another worker takes over, the old submit command fails with a conflict. Scripts that manage their own retries can use `peg agent next --request-id ID`.

### Review a submission

```bash
peg task show WEB-1
peg task approve WEB-1
```

Run these with `PEG_AGENT` unset. Check the submitted branch against the acceptance criteria. To ask for changes, run `peg task return WEB-1 "What's missing"` and the next worker to claim it sees that feedback. Approving marks the task done and unblocks anything waiting on it.

### Connect a remote worker

Run `peg serve` on the planning machine. On the worker machine, forward it over SSH and point `peg work` at it, in separate terminals:

```bash
ssh -N -L 18080:127.0.0.1:8080 planner@planning-host
```

```bash
peg work --server 127.0.0.1:18080 --session devbox-2
```

Run the worker from a checkout with the committed `.peg.toml`. Set `PEG_SERVER` to skip `--server` each time. SSH handles authentication and encryption.

## Configuration

| Variable | What it does |
| --- | --- |
| `PEG_DB` | Database path. Defaults to `~/.peg/peg.db` |
| `PEG_PROJECT` | Default project prefix, so `14` means `WEB-14` |
| `PEG_AGENT` | Name to claim and complete tasks as |
| `PEG_WORK_SESSION` | Session for `peg work` to resume |
| `PEG_SERVER` | Server address for remote workers |
| `PEG_EDITOR` | Editor for `E`. Falls back to `$VISUAL`, `$EDITOR`, then `nvim`, `vim`, `nano`, `vi`, then Git's `core.editor` |

## Contribution

Bug reports, ideas, and PRs are welcome. Read the [commenting guide](docs/commenting.md) for how comments are written, and the [CLI guide](docs/cli-and-clap.md) for how a command goes from clap to the database.

After editing docs, check the rustdoc links:

```powershell
$env:RUSTDOCFLAGS = '-D warnings'
cargo doc --locked --no-deps
cargo doc --locked --no-deps --document-private-items
```
