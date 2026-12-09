# How clap and the peg CLI work

This is a teaching doc. It starts with what clap is and how it thinks, walks through real `peg` commands to show it in action, and only at the end maps all of it onto the files in `src/cli/`.

## Part 1: What clap is

`clap` is a Rust crate that turns the raw text a user types into a typed Rust value.

When you run `peg task depend PEG-2 PEG-1`, the OS hands your program a list of strings:

```
["peg", "task", "depend", "PEG-2", "PEG-1"]
```

Without clap you would write code to check that `task` is a known command, that `depend` is a known subcommand, that exactly two positional arguments follow, and what to print when any of that is wrong. With clap you describe the *shape* of your CLI as Rust types, and clap does the parsing, validation, `--help`, `--version` and error messages for you.

The mental model is one sentence:

> **Structs are commands and their arguments. Enums are "pick one of these".**

### The derive style

clap has two APIs. A builder API (call `Command::new("peg").arg(...)` at runtime) and a derive API, which is what peg uses. With derive you write plain structs and enums and add attributes. A macro generates the parser at compile time.

The four things you need to know:

| Derive | Put it on | Meaning |
|---|---|---|
| `Parser` | the top-level struct | "this is the entry point, give me `::parse()`" |
| `Subcommand` | an enum | "the user picks exactly one variant, each is a subcommand" |
| `Args` | a struct | "a bundle of arguments", reusable inside a parser or a subcommand variant |
| `#[arg(...)]` | a field | tune one argument: flag name, default, env var, and so on |

Doc comments (`///`) are not just comments. clap reads them and uses them as the help text. That is why every field and variant in peg has one.

## Part 2: A tour by example

All output below is from the real binary.

### Example 1: Help comes for free

```
$ peg --help
Token-efficient agent orchestration and project management

Usage: peg [OPTIONS] <COMMAND>

Commands:
  project  Manage projects
  task     Manage tasks
  board    Open the Kanban board
  serve    Run the central server
  connect  Connect to a remote server
  help     Print this message or the help of the given subcommand(s)

Options:
      --json       Emit JSON instead of compact text
      --db <PATH>  Path to the database file [default: ~/.peg/peg.db] [env: PEG_DB=]
  -h, --help       Print help
  -V, --version    Print version
```

Nobody wrote this text as a template. Each line under `Commands:` is the `///` comment on a variant of the `Command` enum, for example `/// Manage tasks.` The `about = "..."` at the top comes from `#[command(about = ...)]` on `Cli`. `peg --version` prints `peg 0.1.0` because `#[command(version)]` reads the version from `Cargo.toml`.

Note the `help` entry. You never defined it. clap adds a `help` subcommand automatically.

### Example 2: Subcommands nest

```
$ peg task --help
Manage tasks

Usage: peg task [OPTIONS] <COMMAND>

Commands:
  create  Create a task
  list    List tasks
  show    Show one task
  depend  Make a task depend on another: `depend PEG-2 PEG-1` means PEG-2 waits for PEG-1
  ready   List unclaimed tasks whose dependencies are complete
  claim   Claim a task
  done    Mark a task done
  help    Print this message or the help of the given subcommand(s)
```

`task` is itself a command that contains an enum of subcommands. clap parses left to right, and each word narrows down which enum variant you are in:

```
peg  task  depend  PEG-2  PEG-1
 │    │      │       │      │
 │    │      │       └──────┴── fields of DependArgs
 │    │      └── TaskCommand::Depend
 │    └── Command::Task
 └── Cli (the top-level struct)
```

After parsing, you hold a value you can pattern-match on:

```rust
Cli {
    global: GlobalArgs { json: false, db: None },
    command: Command::Task(TaskCommand::Depend(DependArgs {
        task: "PEG-2".into(),
        depends_on: "PEG-1".into(),
    })),
}
```

That is the whole trick. The command line becomes a nested value, and the rest of the program is ordinary Rust `match`.

### Example 3: Positional arguments come from field order

```
$ peg task depend --help
Make a task depend on another: `depend PEG-2 PEG-1` means PEG-2 waits for PEG-1

Usage: peg task depend [OPTIONS] <TASK> <DEPENDS_ON>

Arguments:
  <TASK>        The task that waits
  <DEPENDS_ON>  The task it depends on
```

The struct behind it:

```rust
pub struct DependArgs {
    /// The task that waits.
    pub task: TaskKey,
    /// The task it depends on.
    pub depends_on: TaskKey,
}
```

A field with no `#[arg(long)]` is **positional**: it is matched by position, in field order. The placeholder `<DEPENDS_ON>` is the field name uppercased, with `_` kept. Because the type is `TaskKey` and not `Option<TaskKey>`, the argument is **required**. Make it `Option<TaskKey>` and clap would make it optional.

The doc comments here carry real meaning: "The task that waits" versus "The task it depends on". Positional pairs are easy to swap by accident, so the help text is doing real work.

### Example 4: Errors are generated, and the exit code is meaningful

```
$ peg task show
error: the following required arguments were not provided:
  <KEY>

Usage: peg task show <KEY>

For more information, try '--help'.
```

You wrote no error handling for this. `TaskRef` has a required `key: TaskKey` field, the user left it out, and clap printed the message and exited with code `2`. This is a **parse error**, and it happens inside `Cli::parse()`, before any of your code runs.

Compare it with a command that parses fine but isn't built yet:

```
$ peg serve
error: `peg serve` is not implemented yet
$ echo $?
1
```

Here parsing succeeded. The failure came from peg's own code. That difference is worth remembering:

| Who failed | Exit code | Printed by |
|---|---|---|
| clap (bad input) | `2` | clap itself, inside `Cli::parse()` |
| peg (handler returned `Err`) | `1` | `main`, via `eprintln!("error: {err}")` |

### Example 5: Task keys are parsed by clap too

`TaskKey` (in `src/cli/key.rs`) implements `FromStr`, so clap parses and validates a key before any handler runs. It accepts `PEG-14` (project named) or `14` (bare number, resolved against `--project` / `PEG_PROJECT`):

```
$ peg task show PEG-x
error: invalid value 'PEG-x' for '<KEY>': invalid task key 'PEG-x': expected PREFIX-N or N
```

The prefix must follow the project-prefix rule (ASCII letter, then letters or digits) and the number must be plain digits, so `+14` and `PEG--3` are rejected. A handler turns the parsed key into a lookup with `key.resolve(global.project.as_deref())?`, which fails with a clear message if the key is bare and no default project is set.

### Example 6: Global flags work anywhere

```
$ peg --json task list
$ peg task list --json
$ peg task --json list
```

All three mean the same thing. The field is declared like this:

```rust
#[arg(long, global = true)]
pub json: bool,
```

`global = true` tells clap this flag is valid at every level of the command tree, not only before the first subcommand. Without it, `peg task list --json` would be rejected as an unknown argument. A `bool` field with `long` becomes a switch: absent means `false`, present means `true`.

### Example 7: Environment variables as a fallback

```
--db <PATH>  Path to the database file [default: ~/.peg/peg.db] [env: PEG_DB=]
```

```rust
#[arg(long, global = true, env = "PEG_DB", value_name = "PATH")]
pub db: Option<PathBuf>,
```

Resolution order is: the flag on the command line, then the `PEG_DB` env var, then `None`, which `Session::open` in `session.rs` turns into `~/.peg/peg.db`. So these are equivalent:

```
peg --db ./work.db task list
PEG_DB=./work.db peg task list
```

The `env` feature is switched on in `Cargo.toml` (`features = ["derive", "env"]`). Without it, `env = ...` would not compile. `Option<PathBuf>` means "may be absent", and `PathBuf` means clap converts the string to a path for you. `value_name = "PATH"` only changes the placeholder in the help.

### Example 8: Defaults

```rust
#[arg(long, default_value = "127.0.0.1:8080")]
pub addr: String,
```

```
peg serve                          # listens on 127.0.0.1:8080
peg serve --addr 0.0.0.0:9000      # listens everywhere on 9000
```

Compare with `ConnectArgs`, where `addr` has no `long`:

```
peg connect 192.168.1.100:8080
```

Same type, `String`, but one is a `--flag value` pair and the other is positional. The attribute alone decides which.

## Part 3: How the pieces fit together at runtime

Here is the life of one command, `peg task claim PEG-3`:

```
1. OS starts the process with argv = ["peg", "task", "claim", "PEG-3"]

2. main()         calls Cli::parse()
                    clap reads argv, builds a Cli value, or prints an
                    error / help text and exits the process itself.

3. main()         calls cli::run(cli)

4. cli::run       matches on cli.command
                    Command::Task(cmd) => task::run(&global, cmd)

5. task::run      matches on the TaskCommand
                    TaskCommand::Claim(TaskRef { key: "PEG-3" })

6. handler runs   (today: returns Err(NotImplemented). Later: talks to the DB.)

7. back in main   Ok  => ExitCode::SUCCESS
                  Err => print "error: ..." to stderr, ExitCode::FAILURE
```

Two clean layers come out of this. **clap's job ends at step 2.** Everything after is plain Rust with fully typed data. No handler ever sees a string like `"claim"` or has to check whether an argument is missing, because an invalid command line never gets past the parser.

## Part 4: How it is structured in code

Now that the ideas are clear, here are the files.

```
src/
├── main.rs          entry point: parse, run, map result to exit code
├── lib.rs           declares modules (`pub mod cli;` and friends)
└── cli/
    ├── mod.rs       the root: Cli, GlobalArgs, Command, CliError, run()
    ├── project.rs   `peg project ...`
    ├── task.rs      `peg task ...`
    ├── board.rs     `peg board`
    └── network.rs   `peg serve` and `peg connect`
```

### `main.rs`: the thin shell

```rust
fn main() -> ExitCode {
    match cli::run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
```

It does three things: parse, run, translate `Result` into an exit code. There is no logic here on purpose. `main.rs` is a separate binary crate, while everything real lives in the library (`lib.rs`), so integration tests in `tests/peg/` can call the same code. Keep `main` tiny and the library stays testable.

### `cli/mod.rs`: the root and the dispatcher

It holds four things.

**`Cli`** is the `Parser`, the root of the tree. It has two fields: `global` (flattened in) and `command` (the subcommand).

```rust
#[derive(Debug, Parser)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalArgs,

    #[command(subcommand)]
    pub command: Command,
}
```

`#[command(flatten)]` means "splice the fields of `GlobalArgs` in here as if I had written them directly". It lets the shared flags (`--json`, `--db`) live in their own struct, which you can pass around as one value (`&global`) instead of threading two loose booleans and paths through every function.

**`Command`** is the top-level `Subcommand` enum, one variant per top-level word:

```rust
pub enum Command {
    Project(project::ProjectCommand),   // has its own subcommands, so #[command(subcommand)]
    Task(task::TaskCommand),            // same
    Board,                              // unit variant: takes no arguments
    Serve(network::ServeArgs),          // has arguments, but no deeper subcommands
    Connect(network::ConnectArgs),
}
```

There are three kinds of variant, and they map to three situations:

- **Unit variant** (`Board`): a command with nothing after it.
- **Wraps an `Args` struct** (`Serve(ServeArgs)`): a leaf command with arguments.
- **Wraps another `Subcommand` enum** (`Task(TaskCommand)`): a group with more commands under it. This needs `#[command(subcommand)]`.

**`CliError`** is the error type, built with `thiserror`. It has `Peg(#[from] crate::error::Error)`, which wraps any error from the core library using `?`, and `NotImplemented`, which `serve` and `connect` still return. `main` only needs to know about this one type.

**`run()`** is the dispatcher, a single `match` that forwards to the right module:

```rust
pub fn run(cli: Cli) -> Result<(), CliError> {
    let global = cli.global;
    match cli.command {
        Command::Project(cmd) => project::run(&global, cmd),
        Command::Task(cmd) => task::run(&global, cmd),
        Command::Board => board::run(&global),
        Command::Serve(args) => network::serve(&global, args),
        Command::Connect(args) => network::connect(&global, args),
    }
}
```

Because `match` in Rust must be exhaustive, adding a variant to `Command` and forgetting to dispatch it is a **compile error**. The compiler keeps the parser and the handlers in sync.

### One file per command group

Each of `project.rs`, `task.rs`, `network.rs` and `board.rs` follows the same pattern, and each owns *both* halves of its command: the clap definition and the handler.

`task.rs`, for instance, contains:

1. `TaskCommand`, the enum of `create | list | show | depend | ready | claim | done`.
2. The arg structs: `CreateArgs`, `DependArgs`, and `TaskRef`.
3. `pub fn run(global, cmd)`, which matches on `TaskCommand`.

`TaskRef` is a small reuse trick. `show`, `claim` and `done` all take exactly one task key, so they share a single struct instead of three copies.

The header comment in `mod.rs` states the payoff: *adding a command touches one file here plus one variant in `mod.rs`*. In practice, to add `peg task block`:

1. In `task.rs`, add a `Block(TaskRef)` variant with a `///` doc comment.
2. In `task.rs`, add a match arm in `run`.

That is all. `mod.rs` only changes when you add a brand-new top-level group.

### How a handler works

Every command except `serve` and `connect` is wired to the repositories. A handler follows one shape:

```
clap parses  ->  cli::run dispatches  ->  handler calls repository  ->  handler prints (text or --json)
```

`Session` in `session.rs` does the shared steps: `Session::open` finds the database, `project` resolves `--project`, `task` turns a `TaskKey` into a task, `agent` looks up `--agent` and registers it on first use, and `emit` prints either compact text or JSON. `Names` turns the database IDs inside a task into the project prefixes and agent names that output shows.

The CLI layer stays thin. It translates between text and typed values, and the domain logic stays in the library crates below it.

## Quick reference

- `#[derive(Parser)]` on the root struct, `#[derive(Subcommand)]` on enums, `#[derive(Args)]` on argument bundles.
- A field **without** `#[arg(long)]` is positional. **With** it, it's a `--flag`.
- `Option<T>` is optional, `T` is required, `bool` is a switch.
- `///` comments become `--help` text.
- `global = true` makes a flag work at any depth. `flatten` splices a struct's fields in.
- `env = "NAME"` adds an environment-variable fallback (needs the `env` cargo feature).
- clap errors exit `2` and happen before your code. Your own errors exit `1` via `main`.
