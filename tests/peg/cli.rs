// Tests for the `peg` binary: argument parsing, the database location, and the project and
// task commands. Each test runs the real binary on its own temporary database with `PEG_*`
// variables cleared, so the caller's shell cannot leak in.

use std::process::{Command, Output};

use serde_json::Value;

use crate::common::temp_db;

/// `Peg` runs the `peg` binary against a temporary database.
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

    /// Runs `args`, asserts it fails, and returns stderr.
    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "peg {args:?} should fail");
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
            "status": "blocked",
            "priority": "P1",
            "description": "Normalize events.",
            "acceptance_criteria": "[ ] Parse updates",
            "depends_on": [{ "key": "PEG-1", "status": "ready" }],
        })
    );
    let text = peg.ok(&["task", "show", "PEG-2"]);
    assert!(
        text.starts_with("PEG-2    blocked   P1  ACP listener\ndepends on: PEG-1 (ready)\n"),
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
fn errors_name_tasks_by_key_and_exit_with_a_code_per_kind() {
    let peg = Peg::with_project();
    peg.ok(&["--project", "PEG", "task", "create", "parser"]);
    peg.ok(&["task", "status", "PEG-1", "done"]);

    let refused = peg.run(&["--agent", "claude", "task", "claim", "PEG-1"]);
    assert_eq!(refused.status.code(), Some(4));
    let stderr = String::from_utf8(refused.stderr).unwrap();
    assert!(stderr.contains("PEG-1 is not ready"), "{stderr}");

    let missing = peg.run(&["task", "show", "PEG-9", "--json"]);
    assert_eq!(missing.status.code(), Some(3));
    let error: Value = serde_json::from_slice(&missing.stderr).unwrap();
    assert_eq!(error["error"]["kind"], "not_found");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(message.contains("PEG-9"), "{message}");

    assert_eq!(peg.run(&["task", "list"]).status.code(), Some(2));
}

#[test]
fn prefixes_are_case_insensitive() {
    let peg = Peg::new();

    assert_eq!(peg.ok(&["project", "create", "peg"]), "PEG\n");
    peg.ok(&["--project", "peg", "task", "create", "parser"]);

    assert_eq!(peg.json(&["task", "show", "peg-1"])["key"], "PEG-1");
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
         PEG-2    in_review P2  v0.1 approved  [milestone]\n"
    );
}

#[test]
fn edit_changes_only_given_fields_and_clears_with_an_empty_string() {
    let peg = Peg::with_project();
    peg.ok(&[
        "--project",
        "PEG",
        "task",
        "create",
        "parser",
        "-d",
        "old",
        "--criteria",
        "[ ] a",
    ]);

    peg.ok(&[
        "task",
        "edit",
        "PEG-1",
        "--title",
        "CLI parser",
        "-d",
        "",
        "-p",
        "p0",
        "--milestone",
    ]);

    assert_eq!(
        peg.json(&["task", "show", "PEG-1"]),
        serde_json::json!({
            "key": "PEG-1",
            "title": "CLI parser",
            "status": "in_review",
            "priority": "P0",
            "milestone": true,
            "acceptance_criteria": "[ ] a",
        })
    );
    peg.ok(&["task", "edit", "PEG-1", "--no-milestone"]);
    assert!(
        peg.json(&["task", "show", "PEG-1"])
            .get("milestone")
            .is_none()
    );
}

#[test]
fn edit_without_a_field_and_status_active_are_usage_errors() {
    let peg = Peg::with_project();
    peg.ok(&["--project", "PEG", "task", "create", "parser"]);
    for args in [
        &["task", "edit", "PEG-1"][..],
        &["task", "edit", "PEG-1", "--milestone", "--no-milestone"],
        &["task", "status", "PEG-1", "active"],
    ] {
        assert_eq!(peg.run(args).status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn status_moves_a_task_and_ends_an_agents_lease() {
    let peg = Peg::with_project();
    peg.ok(&["--project", "PEG", "task", "create", "parser"]);
    peg.ok(&["--agent", "claude", "task", "claim", "PEG-1"]);

    let line = peg.ok(&["task", "status", "PEG-1", "review"]);

    assert_eq!(line, "PEG-1    in_review P2  parser  (claude)\n");
    assert!(
        peg.json(&["task", "show", "PEG-1"])
            .get("lease_expires_at")
            .is_none()
    );
    peg.ok(&["task", "status", "PEG-1", "blocked"]);
    assert_eq!(peg.json(&["task", "show", "PEG-1"])["status"], "blocked");
}

#[test]
fn undepend_removes_an_edge_and_fails_when_there_is_none() {
    let peg = Peg::with_project();
    for title in ["schema", "parser"] {
        peg.ok(&["--project", "PEG", "task", "create", title]);
    }
    peg.ok(&["task", "depend", "PEG-2", "PEG-1"]);

    assert_eq!(
        peg.ok(&["task", "undepend", "PEG-2", "PEG-1"]),
        "PEG-2 no longer waits for PEG-1\n"
    );
    let stderr = peg.fails(&["task", "undepend", "PEG-2", "PEG-1"]);
    assert!(
        stderr.contains("PEG-2 does not depend on PEG-1"),
        "{stderr}"
    );
}

#[test]
fn delete_removes_a_task_but_refuses_an_active_one() {
    let peg = Peg::with_project();
    for title in ["parser", "schema"] {
        peg.ok(&["--project", "PEG", "task", "create", title]);
    }
    peg.ok(&["--agent", "claude", "task", "claim", "PEG-2"]);

    assert_eq!(peg.ok(&["task", "delete", "PEG-1"]), "PEG-1 deleted\n");
    assert!(peg.fails(&["task", "show", "PEG-1"]).contains("not found"));
    let stderr = peg.fails(&["task", "delete", "PEG-2"]);
    assert!(stderr.contains("is active"), "{stderr}");
}

#[test]
fn any_command_returns_a_task_with_an_expired_lease_to_ready() {
    let peg = Peg::with_project();
    peg.ok(&["--project", "PEG", "task", "create", "parser"]);
    peg.ok(&["--agent", "claude", "task", "claim", "PEG-1"]);
    // Expires the lease in SQL instead of waiting for it.
    rusqlite::Connection::open(&peg.db)
        .unwrap()
        .execute("UPDATE tasks SET lease_expires_at = 1", [])
        .unwrap();

    let shown = peg.json(&["task", "show", "PEG-1"]);

    assert_eq!(shown["status"], "ready");
    assert!(shown.get("assignee").is_none());
}

/// Runs `args` against `peg`'s database as OS user `user`, asserting success.
fn ok_as(peg: &Peg, user: &str, args: &[&str]) -> String {
    let output = bare_command()
        .env("PEG_DB", &peg.db)
        .env("USER", user)
        .env("USERNAME", user)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "peg {args:?} failed");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn history_lists_a_tasks_events_with_their_actors_oldest_first() {
    let peg = Peg::with_project();
    ok_as(
        &peg,
        "kieran",
        &["--project", "PEG", "task", "create", "base"],
    );
    ok_as(
        &peg,
        "kieran",
        &["--project", "PEG", "task", "create", "parser"],
    );
    ok_as(&peg, "kieran", &["task", "depend", "PEG-2", "PEG-1"]);
    ok_as(
        &peg,
        "kieran",
        &["task", "edit", "PEG-2", "--title", "lexer", "-p", "p0"],
    );
    ok_as(&peg, "kieran", &["task", "undepend", "PEG-2", "PEG-1"]);
    ok_as(
        &peg,
        "kieran",
        &[
            "--agent", "claude", "task", "claim", "PEG-2", "--lease", "60",
        ],
    );
    ok_as(
        &peg,
        "kieran",
        &["--agent", "claude", "task", "done", "PEG-2"],
    );

    let text = ok_as(&peg, "kieran", &["task", "history", "PEG-2"]);
    let lines: Vec<&str> = text.lines().map(|l| &l[18..]).collect();
    assert_eq!(
        lines,
        [
            "kieran     created \"parser\" P2",
            "kieran     waits for PEG-1",
            "kieran     edited title",
            "kieran     priority P2 -> P0",
            "kieran     no longer waits for PEG-1",
            "claude     claimed for 60s",
            "claude     completed",
        ]
    );

    let json = peg.json(&["task", "history", "PEG-2", "--limit", "4"]);
    let events: Vec<&str> = json
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    assert_eq!(
        events,
        [
            "priority_changed",
            "dependency_removed",
            "task_claimed",
            "task_completed"
        ]
    );
    assert_eq!(
        json[0]["detail"],
        serde_json::json!({ "from": "P2", "to": "P0" })
    );
    assert_eq!(json[1]["detail"]["depends_on"], "PEG-1");
    assert_eq!(json[3]["actor"], "claude");
}

#[test]
fn history_rejects_a_zero_limit_and_a_missing_task() {
    let peg = Peg::with_project();
    peg.ok(&["--project", "PEG", "task", "create", "parser"]);

    let output = peg.run(&["task", "history", "PEG-1", "--limit", "0"]);
    assert!(!output.status.success());
    let stderr = peg.fails(&["task", "history", "PEG-9"]);
    assert!(stderr.contains("not found"), "{stderr}");
}
