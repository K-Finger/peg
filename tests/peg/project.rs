//! These tests exercise project creation, lookup, updates, and deletion through
//! `ProjectRepository`. They also check sequence allocation and foreign key failures.

use peg::error::Error;
use peg::project::model::{CreateProject, UpdateProject};

use crate::common::{Fx, T0, new_project};

#[test]
fn create_persists_project_with_server_timestamps() {
    let fx = Fx::new();

    let found = fx.projects().find_by_prefix("PEG").unwrap();

    assert_eq!(found.id, fx.project.id);
    assert_eq!(found.name, "peg");
    assert_eq!(
        (found.next_sequence, found.created_at, found.updated_at),
        (1, T0, T0)
    );
    assert_eq!(
        fx.projects().find_by_id(&fx.project.id).unwrap().prefix,
        "PEG"
    );
}

#[test]
fn repeated_create_returns_existing_project_and_other_projects_conflict() {
    let fx = Fx::new();
    fx.clock.advance(5);

    let retried = fx.projects().create(new_project("PEG")).unwrap();
    let renamed = fx.projects().create(CreateProject {
        name: "other".into(),
        ..new_project("PEG")
    });

    assert_eq!(
        (retried.id, retried.created_at),
        (fx.project.id.clone(), T0)
    );
    assert!(matches!(renamed, Err(Error::Conflict(_))), "{renamed:?}");
    assert_eq!(fx.projects().list().unwrap().len(), 1);
}

#[test]
fn list_orders_by_creation_time() {
    let fx = Fx::new();
    fx.clock.advance(1);
    fx.projects().create(new_project("ABC")).unwrap();

    let prefixes: Vec<String> = fx
        .projects()
        .list()
        .unwrap()
        .into_iter()
        .map(|p| p.prefix)
        .collect();

    assert_eq!(prefixes, ["PEG", "ABC"]);
}

#[test]
fn update_writes_only_given_fields() {
    let fx = Fx::new();
    let projects = fx.projects();
    let id = &fx.project.id;
    projects
        .update(
            id,
            UpdateProject {
                name: None,
                description: Some(Some("tracker".into())),
            },
        )
        .unwrap();
    fx.clock.advance(5);

    let renamed = projects
        .update(
            id,
            UpdateProject {
                name: Some("Peg".into()),
                description: None,
            },
        )
        .unwrap();
    let cleared = projects
        .update(
            id,
            UpdateProject {
                name: None,
                description: Some(None),
            },
        )
        .unwrap();

    assert_eq!(
        (renamed.name.as_str(), renamed.description.as_deref()),
        ("Peg", Some("tracker"))
    );
    assert_eq!((cleared.name.as_str(), cleared.description), ("Peg", None));
    assert_eq!(cleared.updated_at, T0 + 5);
}

#[test]
fn operations_on_missing_project_return_not_found() {
    let fx = Fx::new();
    let projects = fx.projects();

    assert!(matches!(
        projects.find_by_id("nope"),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        projects.find_by_prefix("NOPE"),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        projects.next_sequence("nope"),
        Err(Error::NotFound(_))
    ));
    let update = projects.update(
        "nope",
        UpdateProject {
            name: Some("x".into()),
            description: None,
        },
    );
    assert!(matches!(update, Err(Error::NotFound(_))));
}

#[test]
fn create_and_update_reject_unusable_prefixes_and_blank_names() {
    // A prefix forms display IDs like PEG-14, so it must parse back unambiguously.
    let fx = Fx::new();
    for prefix in [
        "", "PE-G", "PE G", "1PEG", "PÉG", "PEG
",
    ] {
        let result = fx.projects().create(new_project(prefix));

        assert!(
            matches!(result, Err(Error::InvalidInput(_))),
            "{prefix:?}: {result:?}"
        );
    }
    let blank = fx.projects().create(CreateProject {
        name: " ".into(),
        ..new_project("OK")
    });
    let renamed = fx.projects().update(
        &fx.project.id,
        UpdateProject {
            name: Some("".into()),
            description: None,
        },
    );

    assert!(matches!(blank, Err(Error::InvalidInput(_))), "{blank:?}");
    assert!(
        matches!(renamed, Err(Error::InvalidInput(_))),
        "{renamed:?}"
    );
    assert_eq!(fx.projects().list().unwrap().len(), 1);
}

#[test]
fn delete_is_refused_while_tasks_reference_project() {
    let fx = Fx::new();
    let task = fx.task("blocker");

    assert!(matches!(
        fx.projects().delete(&fx.project.id),
        Err(Error::Conflict(_))
    ));
    let events = || -> i64 {
        fx.conn
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(events(), 1, "a refused delete keeps the project's events");
    fx.tasks().delete(&task.id).unwrap();
    assert!(fx.projects().delete(&fx.project.id).unwrap());
    assert_eq!(events(), 0, "the project's events go with it");
    assert!(!fx.projects().delete(&fx.project.id).unwrap());
}
