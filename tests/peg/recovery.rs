// Disaster recovery tests for `peg::db` and the repositories on a file database. A child
// process (this test binary re-run on `child_workload`) writes until it exits mid-write or is killed,
// which leaves the database exactly as a crashed server would: no clean shutdown,
// uncheckpointed WAL frames, and possibly a transaction in flight. The parent reopens the
// files and checks that every committed write survived and every invariant still holds.
//
// The suite spawns dozens of processes, so it is opt-in. Run it with
// `cargo test -- --ignored recovery::`.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;

use peg::error::Error;
use peg::task::model::{CreateTask, TaskStatus};
use rusqlite::Connection;

use crate::common::{Fx, LEASE, new_agent, new_task};

const CHILD_DB: &str = "PEG_RECOVERY_DB";
const CHILD_MODE: &str = "PEG_RECOVERY_MODE";
const CHILD_CRASH_AT: &str = "PEG_RECOVERY_CRASH_AT";

/// SQLite VM instructions between progress callbacks, the granularity of crash points.
const STEP_OPS: i32 = 20;

/// Rounds of the `crash` workload. Each round registers, creates, claims, completes, and
/// links one task, so crash points land inside every kind of write transaction.
const CRASH_ROUNDS: u64 = 8;

/// Exit status of a child that reached its crash point.
const CRASH_EXIT_CODE: i32 = 86;

static STEPS: AtomicU64 = AtomicU64::new(0);

/// Child process entry point. Inert unless `PEG_RECOVERY_DB` is set.
///
/// `hold` commits a fixed workload, prints `ready`, and waits to be killed. `crash` runs
/// `CRASH_ROUNDS` rounds, printing `progress` after each, and exits the process at
/// progress callback `PEG_RECOVERY_CRASH_AT`. Without a crash point it prints `steps` and
/// the callback count so the parent can spread crash points across the whole workload.
#[test]
#[ignore = "child process entry point for recovery tests"]
fn child_workload() {
    let Ok(path) = std::env::var(CHILD_DB) else {
        return;
    };
    let mut conn = peg::db::open(&path).unwrap();
    let crash_at: Option<u64> = std::env::var(CHILD_CRASH_AT)
        .ok()
        .map(|v| v.parse().unwrap());
    // Counting starts before the fixture writes its project so crashes can land there too.
    conn.progress_handler(
        STEP_OPS,
        Some(move || {
            let step = STEPS.fetch_add(1, Ordering::Relaxed) + 1;
            if Some(step) == crash_at {
                // Exiting runs no SQLite cleanup, so the files are left as a kill leaves
                // them, without the crash reports and core dumps an abort produces.
                std::process::exit(CRASH_EXIT_CODE);
            }
            false
        }),
    )
    .unwrap();
    let fx = Fx::with_conn(conn);
    let (agents, tasks) = (fx.agents(), fx.tasks());
    if std::env::var(CHILD_MODE).as_deref() == Ok("hold") {
        let agent = fx.agent("holder");
        for title in ["done", "leased"] {
            let task = fx.task(title);
            let claimed = tasks.claim(&task.id, &agent.id, LEASE).unwrap();
            if title == "done" {
                tasks
                    .complete(&task.id, &agent.id, claimed.lease_id.as_deref().unwrap())
                    .unwrap();
            }
        }
        fx.task("waiting");
        println!("ready");
        loop {
            thread::park();
        }
    }
    let mut prev: Option<String> = None;
    for i in 0..CRASH_ROUNDS {
        let agent = agents
            .register(new_agent(&format!("a{}", i % 3), &["rust", "go"]))
            .unwrap();
        let task = fx.task(&format!("t{i}"));
        let claimed = tasks.claim(&task.id, &agent.id, LEASE).unwrap();
        if i % 2 == 0 {
            tasks
                .complete(&task.id, &agent.id, claimed.lease_id.as_deref().unwrap())
                .unwrap();
        }
        if let Some(prev) = &prev {
            tasks.add_dependency(&task.id, prev).unwrap();
        }
        prev = Some(task.id);
        println!("progress {i}");
    }
    println!("steps {}", STEPS.load(Ordering::Relaxed));
}

/// Runs the `crash` workload to completion or to its crash point and returns its output
/// lines and exit code.
fn run_crash_child(path: &str, crash_at: Option<u64>) -> (Vec<String>, Option<i32>) {
    let mut command = child_command(path, "crash");
    if let Some(step) = crash_at {
        command.env(CHILD_CRASH_AT, step.to_string());
    }
    let output = command.output().unwrap();
    let lines = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    (lines, output.status.code())
}

/// Builds a command that re-runs this test binary on `child_workload` in `mode`.
fn child_command(path: &str, mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "recovery::child_workload",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(CHILD_DB, path)
        .env(CHILD_MODE, mode)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Runs `child_workload` in `mode` against `path`, waits for `lines` matching output lines
/// starting with `marker`, then kills the child without letting it shut down.
fn run_child(path: &str, mode: &str, marker: &str, lines: usize) {
    let mut child = child_command(path, mode).spawn().unwrap();
    let stdout = BufReader::new(child.stdout.take().unwrap());
    let seen = stdout
        .lines()
        .map_while(|l| l.ok())
        .filter(|l| l.starts_with(marker))
        .take(lines)
        .count();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(seen, lines, "child exited early");
}

/// Asserts the invariants every crash must preserve: an intact file, satisfied foreign
/// keys, gapless task numbering, and lease and completion columns that match each status.
fn assert_consistent(conn: &Connection) {
    let check: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    let fk_violations: i64 = conn
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_violations, 0);
    let gaps: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM projects p WHERE p.next_sequence - 1 != (
                SELECT COUNT(*) FROM tasks t
                WHERE t.project_id = p.id AND t.sequence_number BETWEEN 1 AND p.next_sequence - 1
             )",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(gaps, 0, "sequence numbers are not gapless");
    let bad_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE NOT CASE status
                WHEN 'active' THEN claimed_by IS NOT NULL AND lease_id IS NOT NULL
                    AND lease_expires_at IS NOT NULL AND completed_at IS NULL
                WHEN 'done' THEN lease_expires_at IS NULL AND completed_at IS NOT NULL
                ELSE lease_expires_at IS NULL AND completed_at IS NULL
             END",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bad_rows, 0, "lease or completion columns contradict status");
}

fn temp_db() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("peg.db").to_str().unwrap().to_owned();
    (dir, path)
}

#[test]
#[ignore = "opt-in recovery suite"]
fn crashing_at_any_point_of_a_write_never_corrupts_or_half_applies() {
    // Crash points spread evenly over the workload's progress callbacks, so with
    // `CRASH_POINTS` well above the number of write transactions, crashes land inside each.
    const CRASH_POINTS: u64 = 48;
    let (dir, path) = temp_db();
    let (lines, code) = run_crash_child(&path, None);
    assert_eq!(
        code,
        Some(0),
        "workload failed without a crash point: {lines:?}"
    );
    let steps: u64 = lines
        .iter()
        .find_map(|l| l.strip_prefix("steps "))
        .unwrap()
        .parse()
        .unwrap();

    thread::scope(|s| {
        for point in 1..=CRASH_POINTS {
            let path = dir.path().join(format!("crash{point}.db"));
            s.spawn(move || {
                let path = path.to_str().unwrap();
                let step = steps * point / (CRASH_POINTS + 1);
                let (lines, code) = run_crash_child(path, Some(step));
                assert_eq!(
                    code,
                    Some(CRASH_EXIT_CODE),
                    "step {step}: child did not crash"
                );
                let conn = peg::db::open(path).unwrap();

                assert_consistent(&conn);
                // Every round the child reported finished is durable.
                let rounds = lines.iter().filter(|l| l.starts_with("progress")).count() as i64;
                let tasks: i64 = conn
                    .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
                    .unwrap();
                assert!(
                    tasks >= rounds,
                    "step {step}: {tasks} tasks < {rounds} rounds"
                );
            });
        }
    });
}

#[test]
#[ignore = "opt-in recovery suite"]
fn committed_claims_survive_a_crash_and_expire_on_the_restarted_server() {
    let (_dir, path) = temp_db();
    run_child(&path, "hold", "ready", 1);

    let fx = Fx::with_conn(peg::db::open(&path).unwrap());
    assert_consistent(&fx.conn);
    let find = |title: &str| {
        fx.tasks()
            .list_by_project(&fx.project.id)
            .unwrap()
            .into_iter()
            .find(|t| t.title == title)
            .unwrap()
    };
    let (done, leased, waiting) = (find("done"), find("leased"), find("waiting"));
    assert_eq!(
        (done.status, leased.status, waiting.status),
        (TaskStatus::Done, TaskStatus::Active, TaskStatus::Todo)
    );
    // The crashed agent's lease outlives the crash and expires on the server clock.
    let stale_lease = leased.lease_id.clone().unwrap();
    let stale_agent = leased.claimed_by.as_deref().unwrap();
    fx.clock.advance(LEASE);
    assert_eq!(fx.tasks().recover_expired_leases().unwrap(), 1);
    assert!(matches!(
        fx.tasks().complete(&leased.id, stale_agent, &stale_lease),
        Err(Error::Conflict(_))
    ));
    let rescuer = fx.agent("rescuer");
    let reclaimed = fx.tasks().claim(&leased.id, &rescuer.id, LEASE).unwrap();
    assert_ne!(reclaimed.lease_id, Some(stale_lease));
}

#[test]
#[ignore = "opt-in recovery suite"]
fn losing_the_shared_memory_file_after_a_crash_loses_no_commits() {
    let (_dir, path) = temp_db();
    run_child(&path, "hold", "ready", 1);
    std::fs::remove_file(format!("{path}-shm")).unwrap();

    let conn = peg::db::open(&path).unwrap();

    assert_consistent(&conn);
    let tasks: i64 = conn
        .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tasks, 3);
}

#[test]
#[ignore = "opt-in recovery suite"]
fn full_disk_rolls_back_the_failed_write_and_recovers_when_space_returns() {
    // `max_page_count` caps the file at its current size, as a full disk would.
    let fx = Fx::new();
    let agent = fx.agent("a");
    let pages: i64 = fx
        .conn
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .unwrap();
    fx.conn
        .pragma_update(None, "max_page_count", pages)
        .unwrap();
    let big = || CreateTask {
        description: Some("x".repeat(4096)),
        ..new_task(&fx.project.id, "big")
    };

    let full = (0..100)
        .map(|_| fx.tasks().create(big()))
        .find_map(Result::err)
        .expect("database never filled");

    assert!(matches!(full, Error::Database(_)), "{full:?}");
    assert_consistent(&fx.conn);
    // Writes that need no new pages still work while the disk is full.
    let created: i64 = fx
        .conn
        .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
        .unwrap();
    if created > 0 {
        let first = fx.tasks().find_by_display_id("PEG", 1).unwrap();
        fx.tasks().claim(&first.id, &agent.id, LEASE).unwrap();
    }
    fx.conn
        .pragma_update(None, "max_page_count", i64::from(u32::MAX))
        .unwrap();
    assert_eq!(
        fx.tasks().create(big()).unwrap().sequence_number,
        created + 1
    );
    assert_consistent(&fx.conn);
}

#[test]
#[ignore = "opt-in recovery suite"]
fn corrupted_pages_fail_reads_with_errors_instead_of_panicking() {
    let (_dir, path) = temp_db();
    {
        let fx = Fx::with_conn(peg::db::open(&path).unwrap());
        for i in 0..200 {
            fx.task(&format!("t{i}"));
        }
        fx.conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
    }
    // Scribble over everything past the first two pages, leaving the header readable.
    let mut bytes = std::fs::read(&path).unwrap();
    for (i, b) in bytes.iter_mut().enumerate().skip(8192) {
        *b = (i * 31 % 251) as u8;
    }
    std::fs::write(&path, bytes).unwrap();

    let conn = match peg::db::open(&path) {
        Ok(conn) => conn,
        Err(e) => return assert!(matches!(e, Error::Database(_)), "{e:?}"),
    };
    let fx_tasks = peg::task::repository::TaskRepository::new(&conn);
    let projects = peg::project::repository::ProjectRepository::new(&conn);
    let outcomes = [
        projects.list().map(drop),
        projects.find_by_prefix("PEG").map(drop),
        fx_tasks.find_by_display_id("PEG", 100).map(drop),
        fx_tasks.recover_expired_leases().map(drop),
    ];
    for outcome in outcomes {
        assert!(
            matches!(
                outcome,
                Ok(()) | Err(Error::Database(_) | Error::NotFound(_))
            ),
            "{outcome:?}"
        );
    }
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .unwrap_or_else(|e| e.to_string());
    assert_ne!(check, "ok", "corruption went undetected");
}

#[test]
#[ignore = "opt-in recovery suite"]
fn backup_under_write_load_is_consistent_and_restorable() {
    let (dir, path) = temp_db();
    let fx = Fx::with_conn(peg::db::open(&path).unwrap());
    let stop = AtomicBool::new(false);
    let backups: Vec<String> = (0..3)
        .map(|i| {
            dir.path()
                .join(format!("backup{i}.db"))
                .to_str()
                .unwrap()
                .to_owned()
        })
        .collect();

    thread::scope(|s| {
        s.spawn(|| {
            let writer = Fx::with_conn(peg::db::open(&path).unwrap());
            let agent = writer.agent("w");
            while !stop.load(Ordering::Relaxed) {
                let task = writer.task("t");
                writer.tasks().claim(&task.id, &agent.id, LEASE).unwrap();
            }
        });
        let outcomes: Vec<_> = backups
            .iter()
            .map(|backup| peg::db::backup(&fx.conn, backup))
            .collect();
        // Stop the writer before a failed backup panics, or the scope never joins it.
        stop.store(true, Ordering::Relaxed);
        for outcome in outcomes {
            outcome.unwrap();
        }
    });

    for backup in &backups {
        let restored = Fx::with_conn(peg::db::open(backup).unwrap());
        assert_consistent(&restored.conn);
        restored.task("after restore");
        assert_consistent(&restored.conn);
    }
    assert!(matches!(
        peg::db::backup(&fx.conn, &backups[0]),
        Err(Error::Database(_))
    ));
}
