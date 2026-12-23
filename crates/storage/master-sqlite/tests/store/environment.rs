//! Project environments: round trips, revisions, the feed and read validation.
use catalog::{
    Actor, CaptureFailure, CapturedFacts, CatalogChange, CatalogEntity, ClearEnvironment,
    EnvironmentConfig, EnvironmentInput, EnvironmentLabel, EnvironmentMessage, ErrorKind,
    FeedCursor, FeedRead, MasterStore, ProjectEnvironment, SaveEnvironment, ShellName, StalePolicy,
    VariableName,
    re_exports::{EnvironmentIdentity, SourceIdentity},
};

use crate::support::{Fixture, at, kind_of, limit, project_id};

fn config(inputs: &[&str]) -> EnvironmentConfig {
    let inputs = inputs
        .iter()
        .map(|path| EnvironmentInput::try_from(*path).expect("path"))
        .collect();
    EnvironmentConfig::new(ShellName::try_from("ci").expect("shell"), inputs).expect("config")
}

fn facts(byte: u8) -> CapturedFacts {
    CapturedFacts {
        identity: EnvironmentIdentity::from_bytes([byte; 32]),
        source: SourceIdentity::from_bytes([byte; 32]),
        config: config(&["nix", "with space"]),
        commit: EnvironmentLabel::try_from("abc123").expect("commit"),
        system: EnvironmentLabel::try_from("x86_64-linux").expect("system"),
        variables: ["CC", "PATH"]
            .map(|name| VariableName::try_from(name).expect("name"))
            .to_vec(),
        at: at(20),
    }
}

async fn save(
    fixture: &Fixture,
    before: Option<&ProjectEnvironment>,
    environment: &ProjectEnvironment,
) {
    let saved = fixture
        .store
        .save_environment(SaveEnvironment {
            environment: environment.clone(),
            expected: before.map(|before| before.revision),
        })
        .await
        .expect("save");
    assert_eq!(&saved, environment);
    let listed = fixture.store.list_environments().await.expect("list");
    assert_eq!(listed, std::slice::from_ref(environment));
    let project = fixture.store.get_project(project_id(1)).await.expect("get");
    assert_eq!(project.environment, Some(environment.summary()));
    assert_eq!(project.change_seq.get(), fixture.head().await);
}

#[tokio::test]
async fn every_state_reads_back_equal_and_reaches_the_feed() {
    let fixture = Fixture::new().await;
    fixture.project(1).await;
    let device = Actor::Device(fixture.device(9).await.parts().device_id);
    let cursor = fixture.head().await;
    let first = ProjectEnvironment::new(project_id(1), config(&[]), at(10));
    save(&fixture, None, &first).await;
    let mut running = first.clone();
    running
        .begin_capture(facts(1).source, device, at(11))
        .expect("begin");
    save(&fixture, Some(&first), &running).await;
    let mut captured = running.clone();
    captured.finish_capture(facts(1)).expect("finish");
    save(&fixture, Some(&running), &captured).await;
    let mut active = captured.clone();
    active
        .activate(facts(1).identity, StalePolicy::Accept, device, at(21))
        .expect("activate");
    save(&fixture, Some(&captured), &active).await;
    let mut again = active.clone();
    again
        .begin_capture(facts(2).source, Actor::Master, at(22))
        .expect("begin");
    let mut failed = again.clone();
    let message = EnvironmentMessage::try_from("error: line one\nline two").expect("message");
    failed
        .fail_capture(CaptureFailure::Evaluation, message, at(23))
        .expect("fail");
    save(&fixture, Some(&active), &again).await;
    save(&fixture, Some(&again), &failed).await;

    let FeedRead::Changes(page) = fixture
        .store
        .session_list_feed_since(FeedCursor::try_from(cursor).expect("cursor"), limit(10))
        .await
        .expect("feed")
    else {
        panic!("snapshot required");
    };
    let [change] = page.items.as_slice() else {
        panic!("{:?}", page.items);
    };
    assert!(matches!(
        &change.change,
        CatalogChange::ProjectUpsert(project) if project.environment == Some(failed.summary())
    ));
}

#[tokio::test]
async fn a_stale_revision_changes_nothing_and_clearing_returns_to_the_baseline() {
    let fixture = Fixture::new().await;
    fixture.project(1).await;
    let conflict = ErrorKind::Conflict {
        entity: CatalogEntity::Environment,
        field: "revision",
    };
    let first = ProjectEnvironment::new(project_id(1), config(&[]), at(10));
    save(&fixture, None, &first).await;
    let head = fixture.head().await;
    let mut second = first.clone();
    second
        .configure(config(&["nix"]), at(11))
        .expect("configure");
    for expected in [None, Some(second.revision)] {
        let command = SaveEnvironment {
            environment: second.clone(),
            expected,
        };
        assert_eq!(
            kind_of(fixture.store.save_environment(command).await),
            conflict
        );
    }
    let clear = |expected| ClearEnvironment {
        project_id: project_id(1),
        expected,
        at: at(12),
    };
    let stale = fixture
        .store
        .clear_environment(clear(second.revision))
        .await;
    assert_eq!(kind_of(stale), conflict);
    assert_eq!(fixture.head().await, head, "no feed position was taken");
    fixture
        .store
        .clear_environment(clear(first.revision))
        .await
        .expect("clear");
    assert!(
        fixture
            .store
            .list_environments()
            .await
            .expect("list")
            .is_empty()
    );
    let project = fixture.store.get_project(project_id(1)).await.expect("get");
    assert_eq!(project.environment, None);
    assert!(fixture.head().await > head);
}

#[tokio::test]
async fn an_unknown_project_and_a_damaged_row_are_named() {
    let fixture = Fixture::new().await;
    let command = SaveEnvironment {
        environment: ProjectEnvironment::new(project_id(1), config(&[]), at(10)),
        expected: None,
    };
    assert_eq!(
        kind_of(fixture.store.save_environment(command.clone()).await),
        ErrorKind::NotFound {
            entity: CatalogEntity::Project
        }
    );
    fixture.project(1).await;
    fixture.store.save_environment(command).await.expect("save");
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE project_environments SET inputs = '../outside'")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_eq!(
        kind_of(fixture.store.list_environments().await),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Environment,
            detail: "inputs"
        }
    );
}
