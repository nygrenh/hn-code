//! Queue rows: payload round trips, revisions, renumbering and the change feed.
use session::{
    ConflictCurrent, ErrorKind, QUEUE_CHANGE_RETENTION, QueueRead, SessionDb, SessionEntity,
    re_exports::{ItemId, ProfileId, RuleId, TurnId},
};
use work_queue::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, ApplyStrategy, ApplyTarget, ApprovalTimeout, Argv,
    BackgroundPayload, BranchName, CommitMessage, Delivery, EditCommand, Effect, EnqueueCommand,
    ExecuteCommand, ExecuteTimeout, ItemPayload, ItemRevision, Lane, LaneKey, Mode, MoveTo,
    PolicyRuleChange, ProfileChoice, RulePattern, SetPolicy, TimeoutChoice, TurnMessage,
    TurnOverrides, TurnPayload, WorkingDir, WorkspacePayload,
};

use crate::support::{Fixture, assert_corrupt, kind_of, turn_payload};

fn inline_message() -> TurnMessage {
    TurnMessage::new(
        work_queue::MessageContent::inline("edited").unwrap(),
        Vec::new(),
    )
    .unwrap()
}

fn policy() -> SetPolicy {
    let glob = AllowRuleSpec {
        tool: AllowRuleTool::new("edit").unwrap(),
        effect: Effect::WriteWorkspace,
        matcher: AllowMatcher::PathGlob(RulePattern::new("src/**").unwrap()),
    };
    let any = AllowRuleSpec {
        tool: AllowRuleTool::new("*").unwrap(),
        effect: Effect::ReadWorkspace,
        matcher: AllowMatcher::Any,
    };
    SetPolicy::new(
        Some(Mode::Plan),
        ProfileChoice::Set(ProfileId::from_bytes([8; 16])),
        TimeoutChoice::Set(ApprovalTimeout::from_millis(30_000).unwrap()),
        vec![
            PolicyRuleChange::Add(glob),
            PolicyRuleChange::Add(any),
            PolicyRuleChange::Remove(RuleId::from_bytes([9; 16])),
        ],
    )
    .unwrap()
}

/// Enqueues `payload` in `lane` and asserts that the row reads back equal.
async fn assert_round_trip(fixture: &mut Fixture, lane: Lane, payload: ItemPayload) -> ItemId {
    let overrides = if payload.kind().allows_overrides() {
        TurnOverrides {
            profile: Some(ProfileId::from_bytes([6; 16])),
            mode: Some(Mode::Ask),
        }
    } else {
        TurnOverrides::default()
    };
    let command = EnqueueCommand::new(lane, payload, overrides, Delivery::NextTurn).unwrap();
    let item = fixture.item_id();
    let plan = fixture.enqueue_plan(item, &command);
    fixture.commit(plan).await;
    let stored = fixture.db.work_item(item).await.expect("read").unwrap();
    assert_eq!(Some(&stored), fixture.session.queue().item(item));
    item
}

#[tokio::test]
async fn every_enqueueable_payload_reads_back_equal() {
    let mut fixture = Fixture::new().await;
    let (item, turn) = fixture.start_turn().await;
    fixture
        .complete(item, session::CompletionPath::Completed)
        .await;
    let turn_lane = [
        turn_payload(),
        ItemPayload::Turn(TurnPayload::Regenerate { turn }),
        ItemPayload::Turn(TurnPayload::EditAndResend {
            turn,
            message: inline_message(),
        }),
        ItemPayload::Turn(TurnPayload::SetPolicy(policy())),
        ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf: turn }),
    ];
    for payload in turn_lane {
        assert_round_trip(&mut fixture, Lane::Turn, payload).await;
    }
    let workspace = [
        WorkspacePayload::Execute(ExecuteCommand {
            argv: Argv::new(vec!["cargo".to_owned(), "test".to_owned()]).unwrap(),
            cwd: WorkingDir::new("crates/x").unwrap(),
            timeout: ExecuteTimeout::from_millis(1000).unwrap(),
        }),
        WorkspacePayload::Commit {
            message: CommitMessage::new("save").unwrap(),
        },
        WorkspacePayload::Apply {
            target: ApplyTarget::DefaultBranch,
            strategy: ApplyStrategy::FastForward,
        },
        WorkspacePayload::Apply {
            target: ApplyTarget::Branch(BranchName::new("main").unwrap()),
            strategy: ApplyStrategy::FastForward,
        },
    ];
    for payload in workspace {
        assert_round_trip(
            &mut fixture,
            Lane::Workspace,
            ItemPayload::Workspace(payload),
        )
        .await;
    }
    assert_round_trip(
        &mut fixture,
        Lane::Background(LaneKey::new("title").unwrap()),
        ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn: turn }),
    )
    .await;
    fixture.assert_reloads().await;
}

#[tokio::test]
async fn a_missing_payload_row_is_corrupt() {
    let mut fixture = Fixture::new().await;
    let item = fixture.enqueue(turn_payload()).await;
    let raw = fixture.raw().await;
    sqlx::query!("DELETE FROM payload_turn")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_corrupt(fixture.db.work_item(item).await, SessionEntity::WorkItem);
}

#[tokio::test]
async fn missing_resource_rows_are_corrupt() {
    let mut fixture = Fixture::new().await;
    let item = fixture.enqueue(turn_payload()).await;
    let raw = fixture.raw().await;
    sqlx::query!("DELETE FROM work_item_resources")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert_corrupt(fixture.db.work_item(item).await, SessionEntity::WorkItem);
    assert_corrupt(fixture.db.load().await, SessionEntity::WorkItem);
}

#[tokio::test]
async fn an_invalid_enum_text_is_corrupt() {
    let mut fixture = Fixture::new().await;
    let item = fixture.enqueue(turn_payload()).await;
    let raw = fixture.raw().await;
    sqlx::query!(
        "UPDATE work_items SET state = 'failed', finished_at = 1, failure_class = 'nonsense'"
    )
    .execute(raw.pool())
    .await
    .expect("tamper");
    assert_corrupt(fixture.db.work_item(item).await, SessionEntity::WorkItem);
}

fn revision_of(fixture: &Fixture, item: ItemId) -> ItemRevision {
    fixture.session.queue().item(item).unwrap().revision()
}

#[tokio::test]
async fn a_stale_item_revision_is_a_conflict_and_leaves_the_row() {
    let mut fixture = Fixture::new().await;
    let item = fixture.enqueue(turn_payload()).await;
    let expected = revision_of(&fixture, item);
    let by = fixture.by();
    let move_edit = EditCommand::Move {
        item,
        expected,
        to: MoveTo::Tail,
    };
    let cancel = EditCommand::Cancel {
        item,
        expected: Some(expected),
    };
    // Both plans see the same revision, and queue-only commits leave the head alone.
    let first = fixture.session.queue().edit(&move_edit, by).unwrap();
    let second = fixture.session.queue().edit(&cancel, by).unwrap();
    let plan = fixture
        .build(|builder, _| {
            builder.queue_all(first);
            Ok(())
        })
        .unwrap();
    let stale = fixture
        .build(|builder, _| {
            builder.queue_all(second);
            Ok(())
        })
        .unwrap();
    fixture.commit(plan).await;
    let before = fixture.db.work_item(item).await.expect("read");
    let current = before.as_ref().unwrap().revision();

    let error = fixture.commit_err(stale).await;
    assert_eq!(
        error.kind(),
        ErrorKind::Conflict {
            entity: SessionEntity::WorkItem,
            field: "item_revision",
            current: ConflictCurrent::ItemRevision(current),
        }
    );
    assert_eq!(fixture.db.work_item(item).await.expect("read"), before);
}

#[tokio::test]
async fn a_move_across_lanes_is_rejected_before_any_write() {
    let mut fixture = Fixture::new().await;
    let turn_item = fixture.enqueue(turn_payload()).await;
    let workspace_item = fixture
        .enqueue(ItemPayload::Workspace(WorkspacePayload::Commit {
            message: CommitMessage::new("save").unwrap(),
        }))
        .await;
    let by = fixture.by();
    let edit = EditCommand::Move {
        item: turn_item,
        expected: revision_of(&fixture, turn_item),
        to: MoveTo::Before(workspace_item),
    };
    assert!(matches!(
        fixture.session.queue().edit(&edit, by).unwrap_err().kind(),
        work_queue::ErrorKind::AnchorNotInLane { .. }
    ));
    fixture.assert_reloads().await;
}

/// Reads the lane order the store holds.
async fn stored_order(fixture: &Fixture) -> Vec<ItemId> {
    let mut items = fixture.db.queue_snapshot(0).await.expect("snapshot").items;
    items.sort_by_key(work_queue::WorkItem::position);
    items.iter().map(work_queue::WorkItem::id).collect()
}

#[tokio::test]
async fn renumbering_a_lane_keeps_the_order() {
    let mut fixture = Fixture::new().await;
    let mut order = Vec::new();
    for _ in 0..3 {
        order.push(fixture.enqueue(turn_payload()).await);
    }
    let [a, b, c] = order[..] else {
        panic!("three items");
    };
    // Repeated halving exhausts the gap between a and b, forcing a renumber.
    let mut mover = c;
    let mut anchor = b;
    let mut renumbered = false;
    for _ in 0..64 {
        let by = fixture.by();
        let edit = EditCommand::Move {
            item: mover,
            expected: revision_of(&fixture, mover),
            to: MoveTo::After(a),
        };
        let mutations = fixture.session.queue().edit(&edit, by).unwrap();
        renumbered = mutations.len() > 1;
        let plan = fixture
            .build(|builder, _| {
                builder.queue_all(mutations);
                Ok(())
            })
            .unwrap();
        fixture.commit(plan).await;
        assert_eq!(stored_order(&fixture).await, [a, mover, anchor]);
        fixture.assert_reloads().await;
        std::mem::swap(&mut mover, &mut anchor);
        if renumbered {
            break;
        }
    }
    assert!(renumbered, "the gap must run out");
    let positions: Vec<i64> = fixture
        .db
        .queue_snapshot(0)
        .await
        .unwrap()
        .items
        .iter()
        .map(|item| item.position().get())
        .collect();
    let unique: std::collections::BTreeSet<_> = positions.iter().collect();
    assert_eq!(unique.len(), positions.len());
    assert!(positions.iter().all(|position| *position > 0));
}

#[tokio::test]
async fn queue_since_returns_current_rows_in_change_order() {
    let mut fixture = Fixture::new().await;
    let first = fixture.enqueue(turn_payload()).await;
    let second = fixture.enqueue(turn_payload()).await;
    let by = fixture.by();
    let edit = EditCommand::Move {
        item: first,
        expected: revision_of(&fixture, first),
        to: MoveTo::Tail,
    };
    let mutations = fixture.session.queue().edit(&edit, by).unwrap();
    let plan = fixture
        .build(|builder, _| {
            builder.queue_all(mutations);
            Ok(())
        })
        .unwrap();
    fixture.commit(plan).await;

    let QueueRead::Delta(delta) = fixture.db.read_queue_since(0).await.expect("read") else {
        panic!("no floor yet");
    };
    let ids: Vec<ItemId> = delta.changes.iter().map(|c| c.item.id()).collect();
    assert_eq!(
        ids,
        [second, first],
        "the moved item coalesces to its last change"
    );
    assert_eq!(delta.changes[1].change_seq, 3);
    let QueueRead::Delta(delta) = fixture.db.read_queue_since(3).await.expect("read") else {
        panic!("no floor yet");
    };
    assert!(delta.changes.is_empty());
}

#[tokio::test]
async fn a_cursor_below_the_floor_requires_a_snapshot() {
    let mut fixture = Fixture::new().await;
    let item = fixture.enqueue(turn_payload()).await;
    let raw = fixture.raw().await;
    let id = item.as_bytes().to_vec();
    let retention = i64::from(QUEUE_CHANGE_RETENTION);
    sqlx::query!(
        "WITH RECURSIVE n(x) AS (SELECT 2 UNION ALL SELECT x + 1 FROM n WHERE x < ?1 + 1)
         INSERT INTO queue_changes (change_seq, item_id, change, item_revision, by_kind, at)
         SELECT x, ?2, 'moved', 1, 'master', 0 FROM n",
        retention,
        id,
    )
    .execute(raw.pool())
    .await
    .expect("fill the feed");
    let next = retention + 2;
    sqlx::query!("UPDATE queue_meta SET next_change_seq = ?1", next)
        .execute(raw.pool())
        .await
        .expect("move the counter");
    raw.close().await;
    // The row in memory is unchanged; one more change passes the retention.
    fixture.enqueue(turn_payload()).await;

    let meta = fixture.db.queue_snapshot(0).await.expect("snapshot").meta;
    assert_eq!(meta.change_floor, 2);
    assert_eq!(
        fixture.db.read_queue_since(1).await.expect("read"),
        QueueRead::SnapshotRequired
    );
    assert!(matches!(
        fixture.db.read_queue_since(2).await.expect("read"),
        QueueRead::Delta(_)
    ));
}

#[tokio::test]
async fn the_snapshot_holds_live_items_and_the_newest_terminal_ones() {
    let mut fixture = Fixture::new().await;
    let mut finished = Vec::new();
    for _ in 0..3 {
        let (item, _) = fixture.start_turn().await;
        fixture
            .complete(item, session::CompletionPath::Completed)
            .await;
        finished.push(item);
    }
    let queued = fixture.enqueue(turn_payload()).await;
    let snapshot = fixture.db.queue_snapshot(2).await.expect("snapshot");
    let ids: Vec<ItemId> = snapshot
        .items
        .iter()
        .map(work_queue::WorkItem::id)
        .collect();
    assert_eq!(ids, [queued, finished[1], finished[2]]);
    assert_eq!(fixture.db.queue_snapshot(0).await.unwrap().items.len(), 1);
    assert_eq!(snapshot.meta.next_change_seq, 11);
    assert_eq!(snapshot.meta.revision, 10);
}

#[tokio::test]
async fn an_unknown_item_id_reads_as_none_and_an_unknown_write_is_corrupt() {
    let fixture = Fixture::new().await;
    let unknown = ItemId::from_bytes([200; 16]);
    assert_eq!(fixture.db.work_item(unknown).await.expect("read"), None);
    let turn = TurnId::from_bytes([200; 16]);
    assert_eq!(fixture.db.user_message(turn).await.expect("read"), None);
    assert!(matches!(
        kind_of(
            fixture
                .db
                .branch_view(
                    turn,
                    session::BranchLimits {
                        max_turns: 8,
                        max_bytes: 1024,
                        include_thinking: false,
                        current: None,
                    }
                )
                .await
        ),
        ErrorKind::NotFound {
            entity: SessionEntity::Turn
        }
    ));
}
