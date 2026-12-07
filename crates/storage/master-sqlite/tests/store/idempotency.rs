//! Idempotency replay, conflict, pending resolution and pruning.
use catalog::{
    CatalogEntity, ErrorKind, IdempotencyState, IdempotentWrite, MasterStore, PendingResolution,
};
use hn_code_master_sqlite::SqliteMasterStore;

use crate::support::{
    Fixture, at, claim_with, kind_of, limit, outcome, project_id, register, session_id,
};

async fn projects(store: &SqliteMasterStore) -> usize {
    store
        .list_projects(catalog::ArchivedFilter::Include, limit(16))
        .await
        .expect("list")
        .len()
}

#[tokio::test]
async fn a_finished_write_replays_its_stored_outcome() {
    let fixture = Fixture::new().await;
    let write = IdempotentWrite {
        claim: claim_with([1; 16], 1),
        outcome: outcome(b"first outcome"),
    };
    fixture
        .store
        .register_project(register(1), write.clone())
        .await
        .expect("register");
    let record = fixture
        .store
        .idempotency_lookup(write.claim.reference)
        .await
        .expect("lookup")
        .expect("record");
    let replayed = record
        .replay(&write.claim.command_kind, &write.claim.digest)
        .expect("replay");
    assert_eq!(replayed.as_bytes(), b"first outcome");
}

#[tokio::test]
async fn a_lookup_with_another_digest_classifies_as_a_conflict() {
    let fixture = Fixture::new().await;
    let write = IdempotentWrite {
        claim: claim_with([1; 16], 1),
        outcome: outcome(b"x"),
    };
    fixture
        .store
        .register_project(register(1), write.clone())
        .await
        .expect("register");
    let record = fixture
        .store
        .idempotency_lookup(write.claim.reference)
        .await
        .expect("lookup")
        .expect("record");
    let other = claim_with([1; 16], 2);
    assert_eq!(
        kind_of(record.replay(&other.command_kind, &other.digest)),
        ErrorKind::IdempotencyConflict
    );
}

#[tokio::test]
async fn reusing_a_key_writes_nothing_and_consumes_no_seq() {
    let fixture = Fixture::new().await;
    let write = fixture.write();
    fixture
        .store
        .register_project(register(1), write.clone())
        .await
        .expect("register");
    let head = fixture.head().await;
    assert_eq!(
        kind_of(fixture.store.register_project(register(2), write).await),
        ErrorKind::IdempotencyConflict
    );
    assert_eq!(fixture.head().await, head);
    assert_eq!(projects(&fixture.store).await, 1);
}

#[tokio::test]
async fn a_rule_failure_rolls_back_the_idempotency_record() {
    let fixture = Fixture::new().await;
    let write = fixture.write();
    let mut command = register(1);
    command.project_id = project_id(1);
    fixture.project(1).await;
    assert!(matches!(
        kind_of(fixture.store.register_project(command, write.clone()).await),
        ErrorKind::Conflict { .. }
    ));
    let record = fixture
        .store
        .idempotency_lookup(write.claim.reference)
        .await
        .expect("lookup");
    assert!(record.is_none());
}

#[tokio::test]
async fn a_pending_record_reads_as_busy_and_lists_its_session() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    let (_, claim) = fixture.creating(project.project_id, 5).await;
    let record = fixture
        .store
        .idempotency_lookup(claim.reference)
        .await
        .expect("lookup")
        .expect("record");
    assert_eq!(record.state, IdempotencyState::Pending);
    assert_eq!(
        kind_of(record.replay(&claim.command_kind, &claim.digest)),
        ErrorKind::Busy
    );
    let pending = fixture
        .store
        .list_pending_idempotency(limit(8))
        .await
        .expect("list");
    assert_eq!(pending.len(), 1);
    let first = pending.first().expect("pending record");
    assert_eq!(first.session_id, session_id(5));
    assert_eq!(first.claim, claim);
}

#[tokio::test]
async fn pending_resolves_to_done_once_and_then_replays() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    let (_, claim) = fixture.creating(project.project_id, 5).await;
    let done = || PendingResolution::Done {
        outcome: outcome(b"recovered"),
        completed_at: at(9),
    };
    fixture
        .store
        .resolve_pending_idempotency(claim.reference, done())
        .await
        .expect("resolve");
    let record = fixture
        .store
        .idempotency_lookup(claim.reference)
        .await
        .expect("lookup")
        .expect("record");
    assert_eq!(
        record
            .replay(&claim.command_kind, &claim.digest)
            .expect("replay")
            .as_bytes(),
        b"recovered"
    );
    assert_eq!(
        kind_of(
            fixture
                .store
                .resolve_pending_idempotency(claim.reference, done())
                .await
        ),
        ErrorKind::NotFound {
            entity: CatalogEntity::Idempotency
        }
    );
    assert!(
        fixture
            .store
            .list_pending_idempotency(limit(8))
            .await
            .expect("list")
            .is_empty()
    );
}

#[tokio::test]
async fn pending_discard_lets_a_retry_run_as_new() {
    let fixture = Fixture::new().await;
    let project = fixture.project(1).await;
    let (_, claim) = fixture.creating(project.project_id, 5).await;
    fixture
        .store
        .resolve_pending_idempotency(claim.reference, PendingResolution::Discard)
        .await
        .expect("discard");
    assert!(
        fixture
            .store
            .idempotency_lookup(claim.reference)
            .await
            .expect("lookup")
            .is_none()
    );
}

#[tokio::test]
async fn resolution_never_touches_a_finished_record() {
    let fixture = Fixture::new().await;
    let write = fixture.write();
    fixture
        .store
        .register_project(register(1), write.clone())
        .await
        .expect("register");
    assert_eq!(
        kind_of(
            fixture
                .store
                .resolve_pending_idempotency(write.claim.reference, PendingResolution::Discard)
                .await
        ),
        ErrorKind::NotFound {
            entity: CatalogEntity::Idempotency
        }
    );
}

#[tokio::test]
async fn prune_removes_old_finished_records_and_keeps_pending_ones() {
    let fixture = Fixture::new().await;
    let write = fixture.write();
    fixture
        .store
        .register_project(register(1), write.clone())
        .await
        .expect("register");
    let project = fixture.project(2).await;
    let (_, pending) = fixture.creating(project.project_id, 5).await;

    assert_eq!(
        fixture.store.prune_idempotency(at(0)).await.expect("prune"),
        0,
        "records created at the bound stay"
    );
    assert_eq!(
        fixture.store.prune_idempotency(at(1)).await.expect("prune"),
        2
    );
    assert!(
        fixture
            .store
            .idempotency_lookup(write.claim.reference)
            .await
            .expect("lookup")
            .is_none()
    );
    assert!(
        fixture
            .store
            .idempotency_lookup(pending.reference)
            .await
            .expect("lookup")
            .is_some()
    );
}
