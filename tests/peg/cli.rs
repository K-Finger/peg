// Tests for the `peg` binary: argument parsing, the database location, and the project
// and task commands end to end. Each test runs the real binary against its own temporary
// database, with the `PEG_*` environment variables cleared so the caller's shell cannot
// leak in.

use std::process::{Command, Output};

use serde_json::Value;

use crate::common::temp_db;

/// A temporary database and a way to run `peg` against it.
struct Peg {
    _dir: tempfile::TempDir,
    db: String,
}

impl Peg {
    fn new() -> Self {
        let (dir, db) = temp_db();
        Self { _dir: dir, db }
    }

    /// A temporary database holding a `PEG` project.
    fn with_project() -> Self {
        let peg = Self::new();
        peg.ok(&["project", "create", "PEG", "voyager"]);
        peg
    }

    fn run(&self, args: &[&str]) -> Output {
        bare_command()
            .env("PEG_DB", &self.db)
            .args(args)
            .output()
            .unwrap()
    }

    /// Runs `args`, asserts success, and returns stdout.
    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "peg {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// Runs `args` with `--json`, asserts success, and parses stdout.
    fn json(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        serde_json::from_str(&self.ok(&args)).unwrap()
    }

    /// Runs `args`, asserts it fails with exit code 1, and returns stderr.
    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(1), "peg {args:?} should fail");
        String::from_utf8(output.stderr).unwrap()
    }
}

/// The `peg` binary with every `PEG_*` variable removed.
fn bare_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_peg"));
    for var in ["PEG_DB", "PEG_PROJECT", "PEG_AGENT"] {
        command.env_remove(var);
    }
    command
}

fn keys(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|t| t["key"].as_str().unwrap())
        .collect()
}

#[test]
fn version_flag_prints_version() {
    let output = bare_command().arg("--version").output().unwrap();

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("peg {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unimplemented_command_fails_with_message() {
    let stderr = Peg::new().fails(&["serve"]);
    assert!(stderr.contains("not implemented"), "{stderr}");
}

#[test]
fn malformed_task_key_and_priority_are_usage_errors() {
    let peg = Peg::new();
    for args in [
        &["task", "show", "PEG-x"][..],
        &["task", "create", "x", "--priority", "p9"],
    ] {
        let output = peg.run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn database_defaults_to_dot_peg_under_home() {
    let home = tempfile::tempdir().unwrap();
    let output = bare_command()
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .args(["project", "create", "PEG"])
        .output()
        .unwrap();

    assert!(output.status.success());
    assert!(home.path().join(".peg").join("peg.db").exists());
}

#[test]
fn project_create_defaults_name_to_prefix_and_list_prints_both() {
    let peg = Peg::new();
    assert_eq!(peg.ok(&["project", "create", "PEG", "voyager"]), "PEG\n");
    peg.ok(&["project", "create", "WEB"]);

    assert_eq!(peg.ok(&["project", "list"]), "PEG  voyager\nWEB  WEB\n");
    let list = peg.json(&["project", "list"]);
    assert_eq!(list[1]["prefix"], "WEB");
    assert_eq!(list[1]["name"], "WEB");
}

#[test]
fn task_commands_without_a_project_name_the_missing_option() {
    let peg = Peg::with_project();
    let stderr = peg.fails(&["task", "list"]);
    assert!(stderr.contains("--project is required"), "{stderr}");
}

#[test]
fn task_create_stores_every_field_and_show_prints_them() {
    let peg = Peg::with_project();
    peg.ok(&["task", "create", "--project", "PEG", "Storage layer"]);
    let created = peg.json(&[
        "task",
        "create",
        "--project",
        "PEG",
        "ACP listener",
        "-d",
        "Normalize events.",
        "--criteria",
        "[ ] Parse updates",
        "-p",
        "high",
        "--depends-on",
        "1",
    ]);
    assert_eq!(created["key"], "PEG-2");

    // A bare number resolves against PEG_PROJECT as well as --project.
    let output = bare_command()
        .env("PEG_DB", &peg.db)
        .env("PEG_PROJECT", "PEG")
        .args(["task", "show", "2", "--json"])
        .output()
        .unwrap();
    let shown: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        shown,
        serde_json::json!({
            "key": "PEG-2",
            "title": "ACP listener",
            "status": "todo",
            "priority": "P1",
            "description": "Normalize events.",
            "acceptance_criteria": "[ ] Parse updates",
            "depends_on": [{ "key": "PEG-1", "status": "todo" }],
        })
    );
    let text = peg.ok(&["task", "show", "PEG-2"]);
    assert!(
        text.starts_with("PEG-2    todo      P1  ACP listener\ndepends on: PEG-1 (todo)\n"),
        "{text}"
    );
}

#[test]
fn task_create_with_an_unknown_prerequisite_creates_nothing() {
    let peg = Peg::with_project();
    let stderr = peg.fails(&[
        "--project",
        "PEG",
        "task",
        "create",
        "x",
        "--depends-on",
        "9",
    ]);
    assert!(stderr.contains("not found"), "{stderr}");
    assert_eq!(peg.ok(&["--project", "PEG", "task", "list"]), "");
}

#[test]
fn ready_lists_a_task_once_its_prerequisite_is_done() {
    let peg = Peg::with_project();
    for title in ["schema", "parser"] {
        peg.ok(&["--project", "PEG", "task", "create", title]);
    }
    assert_eq!(
        peg.ok(&["task", "depend", "PEG-2", "PEG-1"]),
        "PEG-2 waits for PEG-1\n"
    );

    assert_eq!(
        keys(&peg.json(&["--project", "PEG", "task", "ready"])),
        ["PEG-1"]
    );
    peg.ok(&["task", "done", "PEG-1"]);
    assert_eq!(
        keys(&peg.json(&["--project", "PEG", "task", "ready"])),
        ["PEG-2"]
    );
}

#[test]
fn claim_registers_the_agent_and_only_that_agent_completes_the_task() {
    let peg = Peg::with_project();
    peg.ok(&["--project", "PEG", "task", "create", "parser"]);

    let stderr = peg.fails(&["task", "claim", "PEG-1"]);
    assert!(stderr.contains("--agent is required"), "{stderr}");
    let claimed = peg.json(&["--agent", "claude", "task", "claim", "PEG-1"]);
    assert_eq!(claimed["status"], "active");
    assert_eq!(claimed["assignee"], "claude");
    assert!(claimed["lease_expires_at"].is_i64());

    let stderr = peg.fails(&["--agent", "codex", "task", "done", "PEG-1"]);
    assert!(stderr.contains("PEG-1 is held by claude"), "{stderr}");
    assert_eq!(
        peg.ok(&["--agent", "claude", "task", "done", "PEG-1"]),
        "PEG-1 done\n"
    );
    let done = peg.json(&["task", "show", "PEG-1"]);
    assert_eq!(done["status"], "done");
    assert!(done.get("lease_expires_at").is_none());
}

#[test]
fn list_prints_one_line_per_task_with_milestone_and_assignee() {
    let peg = Peg::with_project();
    peg.ok(&["--project", "PEG", "task", "create", "parser", "-p", "p0"]);
    peg.ok(&[
        "--project",
        "PEG",
        "task",
        "create",
        "v0.1 approved",
        "--milestone",
    ]);
    peg.ok(&["--agent", "claude", "task", "claim", "PEG-1"]);

    assert_eq!(
        peg.ok(&["--project", "PEG", "task", "list"]),
        "PEG-1    active    P0  parser  (claude)\n\
         PEG-2    todo      P2  v0.1 approved  [milestone]\n"
    );
}
