# Peg

Peg lets humans plan software projects and coding agents claim work from a shared SQLite database. A human reviews the submitted change before approval unlocks dependent tasks.

[![CI](https://github.com/K-Finger/peg/actions/workflows/ci.yml/badge.svg)](https://github.com/K-Finger/peg/actions/workflows/ci.yml)

## Connect a repository

Install Peg from its source checkout with `cargo install --path . --locked`. In the repository your agents will develop, run:

```powershell
peg init WEB
peg task create "Add a contact link" --criteria "The footer links to /contact on every page."
peg board
```

`peg init WEB` selects the existing `WEB` project or creates it. Plain `peg init` derives a prefix from the folder name. Commit the generated `.peg.toml` so other checkouts select the same project. Commands find the file from subdirectories and stop at the Git checkout boundary. An explicit `--project` or `PEG_PROJECT` takes precedence.

The binding contains the project prefix. Task data lives in `~/.peg/peg.db` on the planning machine. Set `PEG_DB` to use a different database. In the board, press `n` to add a task to Backlog, `E` to edit its title, description, and criteria in your editor (`$PEG_EDITOR`, `$VISUAL`, or `$EDITOR` if set, else the first of `nvim`, `vim`, `nano`, `vi` you have, else Git's `core.editor`), `p` then `1`-`4` to set its priority (1 is urgent), `s` then a letter to change its status, or `q` to exit. The Activity panel under the tasks lists the project's latest events (`1`, `2`, and `3` focus the tasks, details, and Activity panels), and the mouse wheel scrolls whichever panel it is over.

In the tasks panel, `/` searches by ID or title: Enter keeps the search, and Esc clears it. Enter does the work: on a task it opens it in the details panel, and there `h`/`j`/`k`/`l` move to what you want to change and Enter edits it. The title is renamed in place (Enter saves, Esc cancels); the description and criteria open for editing (Tab switches section, Ctrl+S saves, Esc leaves and asks whether to save any changes); and on `+ Add` at the top of the Depends on or Blocking list, a checklist of tasks opens over the tasks panel, leaving out done and canceled tasks unless already linked: move with `j`/`k`, press `/` to search by ID or title (Enter keeps the search, Esc clears it), and press Enter (or click) to link or unlink a task. Linked tasks carry a bar in the box's color, violet for Depends on and coral for Blocking, the highlighted task flashes that color as you toggle it, and tasks that would close a loop are struck through with `↺`. Tab switches between Depends on and Blocking, and Esc closes it. Esc always backs out of whatever is open, a prompt, checklist, or edit, and otherwise returns to the tasks panel; `q` quits from anywhere you are not typing. Enter on a related task jumps to it.

## Onboard a worker

Put the line printed by `peg init` in the project's agent guide:

> When asked to take a task from Peg, run `peg work` and follow the returned task brief.

Launch a coding agent in that checkout and tell it **?Take one task from Peg.?** The command returns the task, acceptance criteria, review feedback, lease expiry, and commands for that assignment. Use `peg work --json` for structured output. An empty queue returns `null` in JSON mode.

The worker implements the task in its workspace. It uses the printed submit command with its actual summary and checks, or the blocker command with the reason it needs help. It can renew before expiry or release the task for another worker. Submitting sends the change to human review. Git remains the mechanism for sharing the code.

### Resume a session

```powershell
peg work --session devbox-1
```

Peg returns the same live assignment when called again for the same session and project. Use a distinct session for each concurrent worker. Peg picks the identity in this order:

1. `--session` or `PEG_WORK_SESSION`.
2. `--agent` or `PEG_AGENT`.
3. The coding session's `CODEX_THREAD_ID`, when present.
4. A generated worker ID. Save the printed resume command in this case. A fresh invocation without an identity starts another worker.

The printed action commands include the lease ID. If a lease expires or another worker takes over, the original submit command fails with a conflict. Use the lower-level `peg agent next --request-id ID` interface when a script manages its own claim retries.

## Review a submission

```powershell
peg task show WEB-1
peg task approve WEB-1
```

Use the planner's shell with `PEG_AGENT` unset. Inspect the submitted branch or worktree and the evidence against the acceptance criteria. To request changes, run `peg task return WEB-1 "Describe the missing behavior"`. The next claim includes that feedback. Approval marks the task done. The worker and reviewer exchange code through their usual Git workflow.

## Connect a remote worker

On the planning machine, run `peg serve`. The worker can forward the loopback listener through SSH. Run these commands in separate terminals on the worker machine.

```sh
ssh -N -L 18080:127.0.0.1:8080 planner@planning-host
```

```sh
peg work --server 127.0.0.1:18080 --session devbox-2
```

Run the worker from a checkout containing the committed `.peg.toml`. Set `PEG_SERVER` to the forwarded address if every `peg work` call uses the same listener. The brief includes remote commands for renewing, releasing, blocking, and submitting the task. SSH supplies authentication and encryption between machines.

## Contributing

Use the [Rust commenting guide](docs/commenting.md) for module headers, item docs, and inline comments. The [CLI contributor guide](docs/cli-and-clap.md) traces a command from clap to the repository and explains how doc comments appear in help.

Check rustdoc links in public and private modules after editing documentation.

```powershell
$env:RUSTDOCFLAGS = '-D warnings'
cargo doc --locked --no-deps
cargo doc --locked --no-deps --document-private-items
```
