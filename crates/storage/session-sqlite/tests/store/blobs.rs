//! The blob registry and the rows that read blobs back.
use event_records::{
    AttachmentName, AttachmentRef, BlobRef, BoundedText, BoundedVec, Content, DiffSummary,
    MediaType, ToolStatus,
};
use session::{
    BlockCompleted, BranchLimits, ResolvedMessage, SessionDb, SessionEntity, ToolDecision,
    TurnClaim, re_exports::BlobDigest,
};
use work_queue::{
    Attachment, Delivery, EditCommand, EnqueueCommand, ItemPayload, Lane, MessageContent,
    TurnMessage, TurnOverrides, TurnPayload,
};

use crate::support::{Fixture, assert_corrupt, model, read_effects, tool_completed, turn_payload};

fn blob_ref(byte: u8) -> BlobRef {
    BlobRef {
        digest: BlobDigest::from_bytes([byte; 32]),
        size: 100,
        media_type: MediaType::new("text/plain").unwrap(),
    }
}

fn blob_payload(byte: u8) -> ItemPayload {
    let blob = blob_ref(byte);
    let content = MessageContent::blob(
        blob.digest,
        work_queue::ContentPreview::new("pre").unwrap(),
        blob.size,
        work_queue::UploadMediaType::new("text/plain").unwrap(),
    )
    .unwrap();
    let attachment = Attachment {
        digest: blob_ref(byte + 1).digest,
        size: blob_ref(byte + 1).size,
        media_type: work_queue::UploadMediaType::new("text/plain").unwrap(),
        name: work_queue::AttachmentName::new("a.txt").unwrap(),
    };
    ItemPayload::Turn(TurnPayload::Turn(
        TurnMessage::new(content, vec![attachment]).unwrap(),
    ))
}

fn command(payload: ItemPayload) -> EnqueueCommand {
    EnqueueCommand::new(
        Lane::Turn,
        payload,
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .unwrap()
}

/// Enqueues a message whose content and attachment are registered uploads.
async fn enqueue_blobs(fixture: &mut Fixture, byte: u8) -> session::re_exports::ItemId {
    let item = fixture.item_id();
    let by = fixture.by();
    let mutation = fixture
        .session
        .queue()
        .enqueue(item, &command(blob_payload(byte)), by)
        .unwrap();
    let plan = fixture
        .build(|builder, _| {
            builder.register_blob(&blob_ref(byte));
            builder.register_blob(&blob_ref(byte + 1));
            builder.queue(mutation);
            Ok(())
        })
        .unwrap();
    fixture.commit(plan).await;
    item
}

#[tokio::test]
async fn an_unreferenced_digest_is_not_authorised() {
    let mut fixture = Fixture::new().await;
    let unknown = BlobDigest::from_bytes([50; 32]);
    assert!(!fixture.db.blob_authorised(unknown).await.unwrap());
    assert_eq!(fixture.db.blob(unknown).await.unwrap(), None);

    // Registered but held by nothing.
    let item = enqueue_blobs(&mut fixture, 10).await;
    let raw = fixture.raw().await;
    sqlx::query!("INSERT INTO blobs (digest, size, created_at) VALUES (zeroblob(32), 1, 0)")
        .execute(raw.pool())
        .await
        .expect("register");
    let lone = BlobDigest::from_bytes([0; 32]);
    assert!(fixture.db.blob(lone).await.unwrap().is_some());
    assert!(!fixture.db.blob_authorised(lone).await.unwrap());
    assert!(
        fixture
            .db
            .blob_authorised(blob_ref(10).digest)
            .await
            .unwrap()
    );
    assert_eq!(
        fixture.db.work_item(item).await.unwrap().as_ref(),
        fixture.session.queue().item(item)
    );
}

#[tokio::test]
async fn replacing_a_payload_releases_its_item_held_blobs_and_rows() {
    let mut fixture = Fixture::new().await;
    let item = enqueue_blobs(&mut fixture, 10).await;
    let by = fixture.by();
    let expected = fixture.session.queue().item(item).unwrap().revision();
    let edit = EditCommand::Replace {
        item,
        expected,
        payload: turn_payload(),
    };
    let mutations = fixture.session.queue().edit(&edit, by).unwrap();
    let plan = fixture
        .build(|builder, _| {
            builder.queue_all(mutations);
            Ok(())
        })
        .unwrap();
    fixture.commit(plan).await;
    assert!(
        !fixture
            .db
            .blob_authorised(blob_ref(10).digest)
            .await
            .unwrap()
    );
    assert!(
        !fixture
            .db
            .blob_authorised(blob_ref(11).digest)
            .await
            .unwrap()
    );
    assert_eq!(
        fixture.db.blob(blob_ref(10).digest).await.unwrap(),
        Some(BlobRef {
            media_type: MediaType::new("application/octet-stream").unwrap(),
            ..blob_ref(10)
        }),
        "the registry row stays until GC"
    );
    assert_eq!(
        fixture.db.work_item(item).await.unwrap().as_ref(),
        fixture.session.queue().item(item)
    );
    let raw = fixture.raw().await;
    let attachments = sqlx::query_scalar!("SELECT count(*) FROM payload_attachments")
        .fetch_one(raw.pool())
        .await
        .unwrap();
    assert_eq!(attachments, 0);
    fixture.assert_reloads().await;
}

#[tokio::test]
async fn a_digest_registered_with_other_values_is_corrupt() {
    let mut fixture = Fixture::new().await;
    enqueue_blobs(&mut fixture, 10).await;
    let mut other = blob_ref(10);
    other.size = 101;
    let item = fixture.item_id();
    let by = fixture.by();
    let mutation = fixture
        .session
        .queue()
        .enqueue(item, &command(turn_payload()), by)
        .unwrap();
    let plan = fixture
        .build(|builder, _| {
            builder.register_blob(&other);
            builder.queue(mutation);
            Ok(())
        })
        .unwrap();
    let (commit, _) = plan.into_parts();
    assert_corrupt(
        fixture.db.commit(&fixture.lease, commit).await,
        SessionEntity::Blob,
    );
    assert_eq!(fixture.db.work_item(item).await.unwrap(), None);
}

#[tokio::test]
async fn a_payload_naming_an_unregistered_blob_fails_at_commit() {
    let mut fixture = Fixture::new().await;
    let item = fixture.item_id();
    let by = fixture.by();
    let mutation = fixture
        .session
        .queue()
        .enqueue(item, &command(blob_payload(30)), by)
        .unwrap();
    let plan = fixture
        .build(|builder, _| {
            builder.queue(mutation);
            Ok(())
        })
        .unwrap();
    let (commit, _) = plan.into_parts();
    assert_corrupt(
        fixture.db.commit(&fixture.lease, commit).await,
        SessionEntity::Session,
    );
    assert_eq!(fixture.db.work_item(item).await.unwrap(), None);
}

#[tokio::test]
async fn transcript_rows_read_their_blobs_back_through_branch_view() {
    let mut fixture = Fixture::new().await;
    let item = enqueue_blobs(&mut fixture, 10).await;
    let message = ResolvedMessage::new(
        Content::Blob {
            blob: blob_ref(10),
            preview: BoundedText::new("pre").unwrap(),
        },
        BoundedVec::new(vec![AttachmentRef {
            blob: blob_ref(11),
            name: AttachmentName::new("a.txt").unwrap(),
        }])
        .unwrap(),
    );
    let claim = TurnClaim {
        item,
        model: Some(model()),
        message,
        at: fixture.now(),
    };
    let plan = fixture.session.claim_turn(claim, &mut fixture.ids).unwrap();
    fixture.commit(plan).await;
    let turn = fixture.session.state().running().unwrap().turn_id();
    let round = fixture.open_round(turn).await;
    let block = fixture.open_block(turn, round, 1, 0).await;
    fixture
        .event(BlockCompleted {
            turn_id: turn,
            block_id: block,
            content: Content::Blob {
                blob: blob_ref(12),
                preview: BoundedText::new("blk").unwrap(),
            },
            partial: false,
        })
        .await;
    let call = fixture
        .request_tool(turn, round, 2, read_effects(), ToolDecision::AutoAllowed)
        .await;
    fixture.start_tool(turn, call, 2).await;
    let mut completed = tool_completed(turn, call, ToolStatus::Ok);
    let output = BlobRef {
        media_type: MediaType::new("application/json").unwrap(),
        ..blob_ref(12)
    };
    completed.output = Some(output.clone());
    completed.capture = Some(event_records::ToolCapture {
        state: event_records::CaptureState::Complete,
        retained_start: 0,
        retained_bytes: output.size,
        total_bytes: Some(output.size),
        loss: None,
        inline: None,
    });
    completed.diff = Some(DiffSummary {
        blob: blob_ref(14),
        files: BoundedVec::empty(),
        files_total: 3,
        insertions: 4,
        deletions: 5,
    });
    fixture.event(completed).await;
    fixture.finish_parent(turn).await;
    fixture.assert_reloads().await;

    let view = fixture
        .db
        .branch_view(
            turn,
            BranchLimits {
                max_turns: 8,
                max_bytes: 1 << 20,
                include_thinking: false,
                current: None,
            },
        )
        .await
        .unwrap();
    assert!(!view.truncated);
    let stored = &view.turns[0];
    let Content::Blob { blob, .. } = &stored.messages[0].content else {
        panic!("message content is a blob");
    };
    assert_eq!(blob, &blob_ref(10));
    assert_eq!(stored.messages[0].attachments[0].blob, blob_ref(11));
    assert_eq!(stored.blocks.len(), 1);
    let children = fixture
        .db
        .read_children(stored.tool_calls[0].tool_call_id, None, 60 * 1024)
        .await
        .unwrap();
    let tool = &children.rows[0];
    assert_eq!(tool.output, Some(output.clone()));
    assert!(
        matches!(&stored.blocks[0].content, Some(Content::Blob { blob, .. }) if blob == &blob_ref(12))
    );
    assert_eq!(
        fixture
            .db
            .blob(output.digest)
            .await
            .unwrap()
            .unwrap()
            .media_type
            .as_str(),
        "application/octet-stream"
    );
    assert_eq!(tool.exit_code, Some(3));
    assert_eq!(tool.summary.as_ref().unwrap().as_str(), "done");
    let diff = tool.diff.as_ref().unwrap();
    assert_eq!(diff.blob, blob_ref(14));
    assert_eq!(
        (diff.files_total, diff.insertions, diff.deletions),
        (3, 4, 5)
    );
    let user = fixture.db.user_message(turn).await.unwrap().unwrap();
    assert_eq!(user.message_id, stored.messages[0].message_id);

    assert!(fixture.db.blob_authorised(output.digest).await.unwrap());
}

#[tokio::test]
async fn branch_view_walks_parents_newest_first_within_its_limits() {
    let mut fixture = Fixture::new().await;
    let mut turns = Vec::new();
    for _ in 0..3 {
        let (item, turn) = fixture.start_turn().await;
        fixture
            .complete(item, session::CompletionPath::Completed)
            .await;
        turns.push(turn);
    }
    let limits = |max_turns| BranchLimits {
        max_turns,
        max_bytes: 1 << 20,
        include_thinking: false,
        current: None,
    };
    let view = fixture.db.branch_view(turns[2], limits(8)).await.unwrap();
    let ids: Vec<_> = view.turns.iter().map(|t| t.turn.turn_id).collect();
    assert_eq!(ids, turns, "root first");
    assert!(!view.truncated);
    let view = fixture.db.branch_view(turns[2], limits(2)).await.unwrap();
    let ids: Vec<_> = view.turns.iter().map(|t| t.turn.turn_id).collect();
    assert_eq!(ids, turns[1..], "older turns are cut");
    assert!(view.truncated);
}

#[tokio::test]
async fn successful_script_manifest_is_inherited_by_the_next_turn_and_rebuild() {
    let mut fixture = Fixture::new().await;
    let (item, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let call = fixture
        .request_tool(turn, round, 7, read_effects(), ToolDecision::AutoAllowed)
        .await;
    fixture.start_tool(turn, call, 7).await;
    fixture.finish_tool(turn, call, ToolStatus::Ok).await;
    let (parent, digest) = fixture
        .session
        .state()
        .running()
        .unwrap()
        .tools()
        .iter()
        .find(|(_, tool)| tool.parent.is_none())
        .map(|(id, tool)| (*id, tool.digest.clone()))
        .unwrap();
    let mut completed = tool_completed(turn, parent, ToolStatus::Ok);
    let manifest = BlobRef {
        media_type: MediaType::new("application/json").unwrap(),
        ..blob_ref(33)
    };
    completed.child_digest = Some(digest);
    completed.store_manifest = Some(manifest.clone());
    fixture.event(completed).await;
    fixture
        .complete(item, session::CompletionPath::Completed)
        .await;
    assert_eq!(
        fixture.db.store_manifest(turn).await.unwrap(),
        Some(manifest.clone())
    );
    let (_, next) = fixture.start_turn().await;
    assert_eq!(
        fixture.db.store_manifest(next).await.unwrap(),
        Some(manifest.clone())
    );
    fixture.assert_reloads().await;
    crate::rebuild::assert_rebuild_matches(&fixture).await;
    assert_eq!(
        fixture.db.store_manifest(next).await.unwrap(),
        Some(manifest)
    );
}
