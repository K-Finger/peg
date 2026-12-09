// Throughput benchmarks for the repositories on a file database, the configuration a peg
// server runs. Ignored by default; run with
// `cargo test --release -- --ignored --nocapture bench::`.

use std::time::{Duration, Instant};

use peg::task::model::TaskStatus;
use peg::task::repository::DEFAULT_READY_LIMIT;

use peg::task::model::UpdateTask;

use crate::common::{Fx, LEASE, lease_of, new_agent, status, temp_db};

/// Runs `op` `n` times and prints the mean latency.
fn time(label: &str, n: u32, mut op: impl FnMut(u32)) -> Duration {
    let start = Instant::now();
    for i in 0..n {
        op(i);
    }
    let per_op = start.elapsed() / n;
    println!("{label:<28} {n:>6} ops  {per_op:>10.2?}/op");
    per_op
}

#[test]
#[ignore = "benchmark"]
fn repository_throughput() {
    let (_dir, path) = temp_db();
    let fx = Fx::with_conn(peg::db::open(&path).unwrap());
    let (agents, tasks) = (fx.agents(), fx.tasks());
    let agent = agents.register(new_agent("a", &["rust"])).unwrap();

    time("open existing database", 200, |_| {
        peg::db::open(&path).unwrap();
    });
    time("create task", 5_000, |i| {
        fx.task(&format!("t{i}"));
    });
    time("heartbeat", 20_000, |_| {
        agents.heartbeat(&agent.id).unwrap()
    });
    time("list_ready (10 of 5k todo)", 200, |_| {
        tasks
            .list_ready(&fx.project.id, DEFAULT_READY_LIMIT)
            .unwrap();
    });
    time("claim + complete", 2_000, |i| {
        let t = tasks.find_by_display_id("PEG", i64::from(i) + 1).unwrap();
        let claimed = tasks.claim(&t.id, &agent.id, LEASE).unwrap();
        tasks.complete(lease_of(&claimed)).unwrap();
    });
    // A server interleaves every statement; more distinct statements than the prepared
    // statement cache holds forces re-preparation on each call.
    time("mixed server loop", 1_000, |i| {
        let seq = i64::from(i) + 2_001;
        let t = tasks.find_by_display_id("PEG", seq).unwrap();
        let next = tasks.find_by_display_id("PEG", seq + 1).unwrap();
        agents.heartbeat(&agent.id).unwrap();
        agents.find_by_id(&agent.id).unwrap();
        agents.find_by_name("a").unwrap();
        agents.list_capabilities(&agent.id).unwrap();
        agents.mark_stale_offline(60).unwrap();
        fx.projects().find_by_prefix("PEG").unwrap();
        tasks.add_dependency(&next.id, &t.id).unwrap();
        tasks.list_dependencies(&next.id).unwrap();
        tasks.list_dependents(&t.id).unwrap();
        tasks.list_subtasks(&t.id).unwrap();
        tasks.remove_dependency(&next.id, &t.id).unwrap();
        tasks.update(&t.id, UpdateTask::default()).unwrap();
        let claimed = tasks.claim(&t.id, &agent.id, LEASE).unwrap();
        tasks.complete(lease_of(&claimed)).unwrap();
        tasks.update(&t.id, status(TaskStatus::Done)).unwrap();
        tasks.recover_expired_leases().unwrap();
        tasks.find_by_id(&t.id).unwrap();
    });
    let first = tasks.find_by_display_id("PEG", 1).unwrap();
    time("find_by_id", 20_000, |_| {
        tasks.find_by_id(&first.id).unwrap();
    });
    time("list_by_project (5k tasks)", 50, |_| {
        tasks.list_by_project(&fx.project.id).unwrap();
    });
    // By now the agent has finished 3,000 tasks, the history a retry lookup must not walk.
    time("claim_next + complete", 1_000, |i| {
        let claimed = tasks
            .claim_next(&fx.project.id, &agent.id, &format!("lease-{i}"), LEASE)
            .unwrap()
            .unwrap();
        tasks.complete(lease_of(&claimed)).unwrap();
    });
}
