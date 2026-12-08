// Tests for `AgentRepository`: registration with capabilities, lookups, heartbeats,
// stale-agent detection at the threshold boundary, and deletion.

use peg::agent::model::{AgentStatus, RegisterAgent};
use peg::error::Error;
use peg::task::model::TaskStatus;

use crate::common::{Fx, T0, new_agent};

#[test]
fn register_persists_agent_with_deduplicated_capabilities() {
    let fx = Fx::new();
    let input = RegisterAgent {
        machine: "devbox".into(),
        token_budget: Some(100_000),
        execution_limit: Some(600),
        ..new_agent("claude@devbox", &["rust", "deploy", "rust"])
    };

    let agent = fx.agents().register(input).unwrap();
    let found = fx.agents().find_by_name("claude@devbox").unwrap();

    assert_eq!(found.id, agent.id);
    assert_eq!(found.machine, "devbox");
    assert_eq!(
        (found.token_budget, found.execution_limit),
        (Some(100_000), Some(600))
    );
    assert_eq!(
        (found.status, found.last_heartbeat_at, found.created_at),
        (AgentStatus::Online, T0, T0)
    );
    assert_eq!(
        fx.agents().list_capabilities(&agent.id).unwrap(),
        ["deploy", "rust"]
    );
}

#[test]
fn repeated_register_from_same_machine_refreshes_the_existing_agent() {
    let fx = Fx::new();
    let first = fx
        .agents()
        .register(new_agent("worker", &["rust", "python"]))
        .unwrap();
    fx.clock.advance(120);
    fx.agents().mark_stale_offline(60).unwrap();

    let retried = fx
        .agents()
        .register(RegisterAgent {
            token_budget: Some(500),
            ..new_agent("worker", &["go"])
        })
        .unwrap();

    assert_eq!(
        (retried.id.as_str(), retried.created_at),
        (first.id.as_str(), T0)
    );
    assert_eq!(
        (
            retried.status,
            retried.last_heartbeat_at,
            retried.token_budget
        ),
        (AgentStatus::Online, T0 + 120, Some(500))
    );
    assert_eq!(fx.agents().list_capabilities(&first.id).unwrap(), ["go"]);
}

#[test]
fn register_rejects_name_held_by_another_machine_without_changes() {
    let fx = Fx::new();
    let original = fx
        .agents()
        .register(new_agent("worker", &["rust"]))
        .unwrap();

    let result = fx.agents().register(RegisterAgent {
        machine: "intruder".into(),
        ..new_agent("worker", &["python"])
    });

    assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
    assert_eq!(
        fx.agents().find_by_id(&original.id).unwrap().machine,
        "host"
    );
    assert_eq!(
        fx.agents().list_capabilities(&original.id).unwrap(),
        ["rust"]
    );
}

#[test]
fn register_rolls_back_agent_when_capability_insert_fails() {
    // Each case breaks one statement that runs after the agent row is written. Renaming
    // `agent_capabilities` fails clearing old links; renaming `capabilities` fails the
    // capability insert. That rename also repoints the `agent_capabilities` foreign key at
    // `moved`, so an empty shadow `capabilities` table lets the insert succeed and fails the link.
    let cases = [
        (
            "clear links",
            "ALTER TABLE agent_capabilities RENAME TO moved",
            "capabilities",
        ),
        (
            "add capability",
            "ALTER TABLE capabilities RENAME TO moved",
            "moved",
        ),
        (
            "link capability",
            "ALTER TABLE capabilities RENAME TO moved;
             CREATE TABLE capabilities (name TEXT PRIMARY KEY);",
            "capabilities",
        ),
    ];
    for (label, sabotage, caps_table) in cases {
        let fx = Fx::new();
        fx.conn.execute_batch(sabotage).unwrap();

        let result = fx.agents().register(new_agent("worker", &["rust"]));

        assert!(
            matches!(result, Err(Error::Database(_) | Error::InvalidInput(_))),
            "{label}: {result:?}"
        );
        assert!(
            fx.agents().list().unwrap().is_empty(),
            "{label}: agent row kept"
        );
        // The table the capability insert targeted must not keep "rust".
        let sql = format!("SELECT COUNT(*) FROM {caps_table}");
        let caps: i64 = fx.conn.query_row(&sql, [], |r| r.get(0)).unwrap();
        assert_eq!(caps, 0, "{label}: capability rows kept");
    }
}

#[test]
fn lookups_of_missing_agent_return_not_found() {
    let fx = Fx::new();

    assert!(matches!(
        fx.agents().find_by_id("nope"),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        fx.agents().find_by_name("nope"),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        fx.agents().heartbeat("nope"),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn list_orders_by_name_and_filters_by_capability() {
    let fx = Fx::new();
    fx.agents()
        .register(new_agent("b-rust", &["rust"]))
        .unwrap();
    fx.agents()
        .register(new_agent("c-python", &["python"]))
        .unwrap();
    fx.agents()
        .register(new_agent("a-rust", &["rust", "python"]))
        .unwrap();

    let names = |agents: Vec<peg::agent::model::Agent>| {
        agents.into_iter().map(|a| a.name).collect::<Vec<_>>()
    };

    assert_eq!(
        names(fx.agents().list().unwrap()),
        ["a-rust", "b-rust", "c-python"]
    );
    assert_eq!(
        names(fx.agents().list_by_capability("rust").unwrap()),
        ["a-rust", "b-rust"]
    );
}

#[test]
fn stale_agent_goes_offline_one_second_past_threshold_and_heartbeat_revives_it() {
    let fx = Fx::new();
    let agent = fx.agent("worker");

    fx.clock.set(T0 + 60);
    assert_eq!(
        fx.agents().mark_stale_offline(60).unwrap(),
        0,
        "heartbeat exactly at the cutoff is fresh"
    );
    fx.clock.set(T0 + 61);
    assert_eq!(fx.agents().mark_stale_offline(60).unwrap(), 1);
    assert_eq!(
        fx.agents().mark_stale_offline(60).unwrap(),
        0,
        "offline agents are not recounted"
    );
    assert_eq!(
        fx.agents().find_by_id(&agent.id).unwrap().status,
        AgentStatus::Offline
    );

    fx.agents().heartbeat(&agent.id).unwrap();

    let revived = fx.agents().find_by_id(&agent.id).unwrap();
    assert_eq!(
        (revived.status, revived.last_heartbeat_at),
        (AgentStatus::Online, T0 + 61)
    );
}

#[test]
fn mark_stale_offline_rejects_non_positive_threshold() {
    let fx = Fx::new();
    fx.agent("worker");

    for threshold in [0, -60] {
        assert!(matches!(
            fx.agents().mark_stale_offline(threshold),
            Err(Error::InvalidInput(_))
        ));
    }
    assert_eq!(fx.agents().list().unwrap()[0].status, AgentStatus::Online);
}

#[test]
fn delete_cascades_capabilities_and_is_refused_only_while_agent_holds_a_lease() {
    let fx = Fx::new();
    let idle = fx.agents().register(new_agent("idle", &["rust"])).unwrap();
    let claimed = fx.claimed("work", "busy");
    let busy = claimed.claimed_by.clone().unwrap();

    assert!(fx.agents().delete(&idle.id).unwrap());
    assert!(!fx.agents().delete(&idle.id).unwrap());
    assert!(fx.agents().list_capabilities(&idle.id).unwrap().is_empty());
    assert!(matches!(fx.agents().delete(&busy), Err(Error::Conflict(_))));
    // Finished work must not pin its agent forever.
    fx.tasks()
        .complete(&claimed.id, &busy, claimed.lease_id.as_deref().unwrap())
        .unwrap();
    assert!(fx.agents().delete(&busy).unwrap());
    let task = fx.tasks().find_by_id(&claimed.id).unwrap();
    assert_eq!((task.status, task.claimed_by), (TaskStatus::Done, None));
}

#[test]
fn delete_keeps_an_agents_events_and_clears_their_agent_reference() {
    let fx = Fx::new();
    let agent = fx.agent("a");
    fx.conn
        .execute(
            "INSERT INTO events (project_id, agent_id, event_type, created_at)
             VALUES (?1, ?2, 'agent_registered', 0)",
            [&fx.project.id, &agent.id],
        )
        .unwrap();

    assert!(fx.agents().delete(&agent.id).unwrap());
    let event_agent: Option<String> = fx
        .conn
        .query_row("SELECT agent_id FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(event_agent, None);
}

#[test]
fn register_rejects_blank_names_machines_and_capabilities_and_non_positive_limits() {
    let fx = Fx::new();
    let cases = [
        ("blank name", new_agent(" ", &[])),
        (
            "blank machine",
            RegisterAgent {
                machine: "".into(),
                ..new_agent("a", &[])
            },
        ),
        ("blank capability", new_agent("a", &["rust", ""])),
        (
            "zero token budget",
            RegisterAgent {
                token_budget: Some(0),
                ..new_agent("a", &[])
            },
        ),
        (
            "negative execution limit",
            RegisterAgent {
                execution_limit: Some(-1),
                ..new_agent("a", &[])
            },
        ),
    ];

    for (label, input) in cases {
        let result = fx.agents().register(input);

        assert!(
            matches!(result, Err(Error::InvalidInput(_))),
            "{label}: {result:?}"
        );
    }
    assert!(fx.agents().list().unwrap().is_empty());
}
