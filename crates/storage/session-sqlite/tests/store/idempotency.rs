//! Session-scoped idempotency: replay, conflict and retention.
use session::{
    ActorKey, CommandKindText, ErrorKind, IDEMPOTENCY_RETENTION, IdempotencyOutcome,
    IdempotencyRecord, IdempotencyRef, IdempotencyStatus, PlannedCommit, SessionDb, SessionEntity,
    check_idempotency,
    re_exports::{CommandDigest, CommandKind, IdempotencyKey, ItemId},
};
use work_queue::{Delivery, EnqueueCommand, Lane, TurnOverrides};

use crate::support::{Fixture, at, device, master_id, turn_payload};

fn reference(key: u8) -> IdempotencyRef {
    IdempotencyRef {
        actor_key: ActorKey::of(device(), master_id()),
        key: IdempotencyKey::from_bytes([key; 16]),
    }
}

fn record(key: u8, digest: u8, item: ItemId) -> IdempotencyRecord {
    IdempotencyRecord {
        reference: reference(key),
        command_kind: CommandKindText::Queue(CommandKind::Enqueue),
        digest: CommandDigest::from_bytes([digest; 32]),
        item_id: Some(item),
        outcome: IdempotencyOutcome::new(vec![digest; 4]).unwrap(),
        created_at: at(1000),
    }
}

/// Plans an enqueue carrying `record(key, digest, ..)`.
fn plan(fixture: &mut Fixture, key: u8, digest: u8) -> (ItemId, PlannedCommit) {
    let item = fixture.item_id();
    let command = EnqueueCommand::new(
        Lane::Turn,
        turn_payload(),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .unwrap();
    let by = fixture.by();
    let mutation = fixture.session.queue().enqueue(item, &command, by).unwrap();
    let row = record(key, digest, item);
    let plan = fixture
        .build(|builder, _| {
            builder.queue(mutation);
            builder.idempotency(row);
            Ok(())
        })
        .unwrap();
    (item, plan)
}

#[tokio::test]
async fn the_same_key_and_command_replays_the_stored_outcome_with_no_second_item() {
    let mut fixture = Fixture::new().await;
    let (item, first) = plan(&mut fixture, 1, 7);
    fixture.commit(first).await;
    let stored = fixture.db.idempotency(reference(1)).await.expect("read");
    assert_eq!(stored, Some(record(1, 7, item)));

    let digest = CommandDigest::from_bytes([7; 32]);
    let status = check_idempotency(stored.as_ref(), &digest).expect("check");
    assert!(matches!(
        status,
        IdempotencyStatus::Replay(outcome) if outcome.as_bytes() == [7; 4]
    ));

    let (second, again) = plan(&mut fixture, 1, 7);
    let error = fixture.commit_err(again).await;
    assert!(matches!(
        error.kind(),
        ErrorKind::Conflict {
            entity: SessionEntity::Idempotency,
            ..
        }
    ));
    assert_eq!(fixture.db.work_item(second).await.expect("read"), None);
}

#[tokio::test]
async fn the_same_key_with_another_digest_is_an_idempotency_conflict() {
    let mut fixture = Fixture::new().await;
    let (_, first) = plan(&mut fixture, 1, 7);
    fixture.commit(first).await;
    let before = fixture.db.load().await.expect("load");

    let (second, other) = plan(&mut fixture, 1, 8);
    assert_eq!(
        fixture.commit_err(other).await.kind(),
        ErrorKind::IdempotencyConflict
    );
    assert_eq!(fixture.db.work_item(second).await.expect("read"), None);
    assert_eq!(fixture.db.load().await.expect("load"), before);

    let stored = fixture.db.idempotency(reference(1)).await.expect("read");
    let digest = CommandDigest::from_bytes([8; 32]);
    assert_eq!(
        check_idempotency(stored.as_ref(), &digest)
            .unwrap_err()
            .kind(),
        ErrorKind::IdempotencyConflict
    );
}

#[tokio::test]
async fn a_key_pruned_beyond_the_retention_counts_as_new() {
    let mut fixture = Fixture::new().await;
    let (_, first) = plan(&mut fixture, 1, 7);
    fixture.commit(first).await;

    // One row at retention capacity with newer rows; a commit then prunes the oldest.
    let retention = i64::from(IDEMPOTENCY_RETENTION);
    let raw = fixture.raw().await;
    sqlx::query!(
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < ?1 - 1)
         INSERT INTO idempotency (actor_key, idempotency_key, command_kind, command_digest, result, created_at)
         SELECT zeroblob(32), randomblob(16), 'enqueue', zeroblob(32), x'', 2000 + x FROM n",
        retention,
    )
    .execute(raw.pool())
    .await
    .expect("fill");
    let count = sqlx::query_scalar!("SELECT count(*) FROM idempotency")
        .fetch_one(raw.pool())
        .await
        .expect("count");
    assert_eq!(count, retention);

    let (_, newest) = plan(&mut fixture, 2, 7);
    fixture.commit(newest).await;

    assert_eq!(
        sqlx::query_scalar!("SELECT count(*) FROM idempotency")
            .fetch_one(raw.pool())
            .await
            .expect("count"),
        retention
    );
    let pruned = fixture.db.idempotency(reference(1)).await.expect("read");
    assert_eq!(pruned, None);
    let digest = CommandDigest::from_bytes([9; 32]);
    assert!(matches!(
        check_idempotency(pruned.as_ref(), &digest).expect("check"),
        IdempotencyStatus::New
    ));
    raw.close().await;
}
