// Tests for `TaskRepository` under concurrent writers. Each thread opens its own connection
// to one file database, as separate server workers would when serving agents on different
// machines. A `Barrier` releases the threads together to maximize interleaving.

use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use peg::error::{Error, Result};
use peg::task::repository::{DEFAULT_READY_LIMIT, TaskRepository};
use rusqlite::Connection;

use crate::common::{Fx, LEASE, ManualClock, new_task};

/// Seeds a file database with `Fx`'s `PEG` project and returns the directory, path, and fixture.
fn shared_db() -> (tempfile::TempDir, String, Fx) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("peg.db").to_str().unwrap().to_owned();
    let fx = Fx::with_conn(peg::db::open(&path).unwrap());
    (dir, path, fx)
}

/// Runs `op` on `n` threads, each with its own connection, and returns their results.
fn race<T: Send>(
    path: &str,
    clock: &ManualClock,
    n: usize,
    op: impl Fn(usize, TaskRepository) -> Result<T> + Sync,
) -> Vec<Result<T>> {
    let barrier = Barrier::new(n);
    thread::scope(|s| {
        let handles: Vec<_> = (0..n)
            .map(|i| {
                let (barrier, op) = (&barrier, &op);
                s.spawn(move || {
                    let conn: Connection = peg::db::open(path).unwrap();
                    barrier.wait();
                    op(i, TaskRepository::with_clock(&conn, clock))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    })
}

#[test]
fn concurrent_claims_by_different_agents_have_exactly_one_winner() {
    let (_dir, path, fx) = shared_db();
    let task = fx.task("contested");
    let agents: Vec<String> = (0..8).map(|i| fx.agent(&format!("agent-{i}")).id).collect();

    let results = race(&path, &fx.clock, agents.len(), |i, tasks| {
        tasks.claim(&task.id, &agents[i], LEASE)
    });

    let winners: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    assert_eq!(winners.len(), 1, "{results:?}");
    assert!(
        results
            .iter()
            .all(|r| matches!(r, Ok(_) | Err(Error::Conflict(_)))),
        "{results:?}"
    );
    assert_eq!(
        fx.tasks().find_by_id(&task.id).unwrap().claimed_by,
        winners[0].claimed_by
    );
}

#[test]
fn concurrent_opposing_dependencies_cannot_form_a_cycle() {
    let (_dir, path, fx) = shared_db();
    let pair = [fx.task("a").id, fx.task("b").id];

    let results = race(&path, &fx.clock, 2, |i, tasks| {
        tasks.add_dependency(&pair[i], &pair[1 - i])
    });

    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    assert!(
        results
            .iter()
            .any(|r| matches!(r, Err(Error::CyclicDependency))),
        "{results:?}"
    );
}

#[test]
fn concurrent_creates_receive_unique_gapless_sequence_numbers() {
    let (_dir, path, fx) = shared_db();
    let project_id = &fx.project.id;

    let results = race(&path, &fx.clock, 4, |_, tasks| {
        (0..5)
            .map(|_| {
                tasks
                    .create(new_task(project_id, "t"))
                    .map(|t| t.sequence_number)
            })
            .collect::<Result<Vec<_>>>()
    });

    let mut sequences: Vec<i64> = results.into_iter().flat_map(Result::unwrap).collect();
    sequences.sort_unstable();
    assert_eq!(sequences, (1..=20).collect::<Vec<_>>());
}

#[test]
fn agents_racing_through_a_changing_dag_complete_every_task_exactly_once() {
    // Four agents loop list_ready, claim, complete while two linkers add random edges. The
    // DAG keeps changing under the agents, so claims must re-check dependencies atomically
    // and concurrent cycle checks must serialize. Linkers stop after `LINK_ATTEMPTS` and
    // yield between writes: SQLite's lock wait is unfair, so writers in a tight loop can
    // starve another connection past its busy timeout.
    const TASKS: usize = 60;
    const LINK_ATTEMPTS: usize = 100;
    const AGENTS: usize = 4;
    let (_dir, path, fx) = shared_db();
    let ids: Vec<String> = (0..TASKS).map(|i| fx.task(&format!("t{i}")).id).collect();
    let agents: Vec<String> = (0..AGENTS).map(|i| fx.agent(&format!("a{i}")).id).collect();
    let done = AtomicUsize::new(0);

    let results = race(&path, &fx.clock, AGENTS + 2, |i, tasks| {
        let mut completed = Vec::new();
        if i >= AGENTS {
            // Linear congruential generator; a fixed seed per linker keeps runs comparable.
            let mut seed = i as u64;
            for _ in 0..LINK_ATTEMPTS {
                if done.load(Ordering::Relaxed) == TASKS {
                    break;
                }
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let (a, b) = ((seed >> 33) as usize % TASKS, (seed >> 13) as usize % TASKS);
                match tasks.add_dependency(&ids[a], &ids[b]) {
                    Ok(_) | Err(Error::CyclicDependency | Error::InvalidInput(_)) => {}
                    Err(e) => return Err(e),
                }
                thread::yield_now();
            }
            return Ok(completed);
        }
        while done.load(Ordering::Relaxed) < TASKS {
            for task in tasks.list_ready(&fx.project.id, DEFAULT_READY_LIMIT)? {
                match tasks.claim(&task.id, &agents[i], LEASE) {
                    Ok(claimed) => {
                        tasks.complete(&task.id, claimed.lease_id.as_deref().unwrap())?;
                        completed.push(task.id);
                        done.fetch_add(1, Ordering::Relaxed);
                        break;
                    }
                    Err(Error::Conflict(_)) => {}
                    Err(e) => return Err(e),
                }
            }
            thread::yield_now();
        }
        Ok(completed)
    });

    let mut completed: Vec<String> = results.into_iter().flat_map(Result::unwrap).collect();
    completed.sort_unstable();
    let mut expected = ids.clone();
    expected.sort_unstable();
    assert_eq!(
        completed, expected,
        "each task must be completed exactly once"
    );
    let cycles: i64 = fx
        .conn
        .query_row(
            "WITH RECURSIVE reach(src, id) AS (
                SELECT task_id, depends_on_id FROM task_dependencies
                UNION
                SELECT r.src, td.depends_on_id FROM reach r JOIN task_dependencies td ON td.task_id = r.id
             )
             SELECT COUNT(*) FROM reach WHERE src = id",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cycles, 0, "concurrent edges formed a cycle");
}

#[test]
fn concurrent_claim_next_gives_each_agent_a_different_task() {
    let (_dir, path, fx) = shared_db();
    let tasks: Vec<String> = (0..5).map(|i| fx.task(&format!("t{i}")).id).collect();
    let agents: Vec<String> = (0..8).map(|i| fx.agent(&format!("agent-{i}")).id).collect();

    let results = race(&path, &fx.clock, agents.len(), |i, repo| {
        repo.claim_next(&fx.project.id, &agents[i], &format!("lease-{i}"), LEASE)
    });

    let mut claimed: Vec<String> = results
        .into_iter()
        .filter_map(|r| r.unwrap().map(|t| t.id))
        .collect();
    claimed.sort_unstable();
    let mut expected = tasks.clone();
    expected.sort_unstable();
    assert_eq!(claimed, expected);
}

#[test]
fn concurrent_retries_of_one_claim_next_claim_a_single_task() {
    let (_dir, path, fx) = shared_db();
    for i in 0..4 {
        fx.task(&format!("t{i}"));
    }
    let agent = fx.agent("a");

    let results = race(&path, &fx.clock, 6, |_, repo| {
        repo.claim_next(&fx.project.id, &agent.id, "lease-1", LEASE)
    });

    let claimed: Vec<String> = results
        .into_iter()
        .map(|r| r.unwrap().unwrap().id)
        .collect();
    assert!(claimed.windows(2).all(|w| w[0] == w[1]), "{claimed:?}");
    let active = fx
        .tasks()
        .list_by_project(&fx.project.id)
        .unwrap()
        .into_iter()
        .filter(|t| t.status == peg::task::model::TaskStatus::Active)
        .count();
    assert_eq!(active, 1);
}
