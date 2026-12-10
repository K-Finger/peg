# How Peg parses CLI commands

This guide follows one command from shell arguments to a SQLite write. Contributors can use the same path to find a handler or add an option. The [README](../README.md) shows the worker and reviewer workflow.

## Follow a dependency command

```sh
peg task depend PEG-2 PEG-1
```

This command makes `PEG-2` wait for `PEG-1`. The waiting task comes first.

1. The operating system passes the command-line arguments to [main.rs](../src/main.rs).
2. `Cli::parse()` uses clap to build `Command::Task(TaskCommand::Depend(args))`. The two keys become fields of `DependArgs`.
3. [cli::run](../src/cli/mod.rs) dispatches the task command. The [task handler](../src/cli/task.rs) opens a `Session`, resolves both keys, and calls `TaskRepository::add_dependency`.
4. The repository checks the proposed edge and writes it in one transaction. The handler prints the result using project keys.

## Derive the parser

```rust
#[derive(Debug, Args)]
pub struct DependArgs {
    /// The task that waits.
    pub task: TaskKey,
    /// The task it depends on.
    pub depends_on: TaskKey,
}
```

The `Args` derive collects fields into an argument group. Both fields above are required positional arguments. Declaration order determines which key goes into each field. Run `peg task depend --help` to see their names and descriptions. Clap uses the field doc comments as help text.

Peg uses three derives to describe the command tree.

| Derive         | Rust item        | Purpose                               |
|----------------|------------------|---------------------------------------|
| `Parser`       | `Cli`            | Parses the complete command line.     |
| `Subcommand`   | `TaskCommand`    | Selects an operation such as claim.   |
| `Args`         | `ClaimArgs`      | Reads the task key and lease length.  |

`Cli` combines `GlobalArgs` with a `Command`. The attribute `#[command(flatten)]` places the shared flags directly on the parser. The attribute `#[command(subcommand)]` makes clap read the next word as a command name. `Board` takes no arguments. `Serve(ServeArgs)` takes listener options. `Task(TaskCommand)` introduces another level of commands. Use `peg --help` or `peg task --help` to see the current command list.

## Resolve flags and keys

```sh
peg --project PEG --json task show 14
peg task show PEG-14 --json
```

Both commands read the same task. [TaskKey](../src/cli/key.rs) parses the prefix and sequence. A full key supplies its own prefix. A bare number uses `--project`, `PEG_PROJECT`, or the project prefix from `.peg.toml` in the checkout. Invalid input such as `PEG-x` fails during argument parsing.

```rust
#[arg(long, global = true, env = "PEG_DB", value_name = "PATH")]
pub db: Option<PathBuf>,
```

Here `long` names the flag `--db`. The `global` setting allows it before or after the subcommand. An explicit flag takes precedence over the environment variable. When both are absent, [Session::open](../src/cli/session.rs) selects `~/.peg/peg.db`.

The listener's `--addr` flag defaults to `127.0.0.1:8080`. The client takes its address as a positional argument. Both definitions live in [network.rs](../src/cli/network.rs).

## Read an error

```sh
peg task show
peg --json task show PEG-999
```

The first command omits the required key. Clap prints a usage error before opening the database. If the second command names a missing task, the handler returns an error, and `main` prints its JSON kind and message to stderr.

| Exit code   | Meaning                                      |
|-------------|----------------------------------------------|
| `0`         | The command succeeded.                       |
| `1`         | The environment, database, or output failed. |
| `2`         | An argument or input value was invalid.      |
| `3`         | The named resource did not exist.            |
| `4`         | The requested write conflicted with state.   |

## Add a task subcommand

1. Add a variant to `TaskCommand` and describe its action with a `///` comment. Reuse `TaskRef` for a command that only accepts a task key. Use a dedicated argument struct when the command needs additional fields.
2. Match the variant in `task::run`. Resolve display keys through `Session` and call the service or repository that owns the operation.
3. Check the command's help and exercise the new behavior through the binary. The [CLI tests](../tests/peg/cli.rs) run commands against a temporary database.
