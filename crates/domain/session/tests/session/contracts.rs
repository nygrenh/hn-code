//! Port object safety, auto traits, content limits, branch views and idempotency.

use std::path::Path;

use event_records::{
    ArgsContent, BlobRef, BlockKind, BoundedText, Content, MediaType, REPLAY_MEDIA_TYPE,
    ReplayBody, ReplayContent,
};
use hn_code_session::{
    ActorInstance, ActorKey, BlockRecord, BlockState, BranchLimits, BranchTurn, BranchViewBuilder,
    BudgetStep, CommandKindText, CommitReceipt, ContentPlacement, ErrorKind, EventPage, Fence,
    IdempotencyOutcome, IdempotencyRecord, IdempotencyRef, IdempotencyStatus, Lease,
    MAX_ARGS_INLINE_BYTES, MAX_CONTENT_PREVIEW_BYTES, MAX_INLINE_TEXT_BYTES, MessageOrigin,
    MessageRecord, OpenMode, PlannedCommit, QueueRead, ResolvedMessage, RoundRecord, Session,
    SessionCommit, SessionDb, SessionSnapshot, SessionStore, SessionSummary, TurnRecord,
    check_idempotency, content_preview, place_args, place_text,
    re_exports::{
        Actor, BlobDigest, BlockId, CommandKind, EventSeq, IdempotencyKey, ItemId, MessageId,
    },
};
use work_queue::{
    Attachment, AttachmentName, CommandDigestBuilder, ContentPreview, MessageContent, TurnMessage,
};

use crate::fixtures::{Harness, at, device, master_id, seed};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn values_and_ports_have_the_intended_auto_traits() {
    assert_send_sync::<Box<dyn SessionStore>>();
    assert_send_sync::<Box<dyn SessionDb>>();
    assert_send_sync::<Session>();
    assert_send_sync::<SessionCommit>();
    assert_send_sync::<PlannedCommit>();
    assert_send_sync::<CommitReceipt>();
    assert_send_sync::<SessionSnapshot>();
    assert_send_sync::<SessionSummary>();
    assert_send_sync::<Lease>();
    assert_send_sync::<hn_code_session::BranchView>();
    assert_send_sync::<hn_code_session::Error>();
    assert_send_sync::<EventPage>();
    assert_send_sync::<QueueRead>();
    assert_send_sync::<hn_code_session::ChildPage>();
    assert_send_sync::<hn_code_session::OpenChildren>();
    assert_send_sync::<hn_code_session::ScriptPage>();
}

/// Compiles only while both traits stay object-safe, and every future `Send`.
#[expect(dead_code, reason = "only compiled, never run")]
fn ports_are_object_safe_and_futures_are_send(
    store: &dyn SessionStore,
    db: &dyn SessionDb,
    lease: &Lease,
    commit: SessionCommit,
    path: &Path,
    meta: hn_code_session::SessionMeta,
    genesis: SessionCommit,
) {
    fn send<F: std::future::Future + Send>(_: F) {}
    let limits = BranchLimits {
        max_turns: 1,
        max_bytes: 1,
        include_thinking: false,
        current: None,
    };
    let turn = hn_code_session::re_exports::TurnId::from_bytes([0; 16]);
    let item = ItemId::from_bytes([0; 16]);
    let approval = hn_code_session::re_exports::ApprovalId::from_bytes([0; 16]);
    let digest = BlobDigest::of(b"");
    send(store.create(path, meta, genesis));
    send(store.open(path, OpenMode::Writer));
    send(store.open(path, OpenMode::ReadOnly));
    send(db.meta());
    send(db.acquire(ActorInstance::from_bytes([0; 16]), at(0)));
    send(db.verify_chain());
    send(db.load());
    send(db.commit(lease, commit));
    send(db.rebuild_projections(lease));
    send(db.read_events(EventSeq::FIRST, 1));
    send(db.read_queue_since(0));
    send(db.queue_snapshot(64));
    send(db.work_item(item));
    send(db.branch_view(turn, limits));
    send(db.read_children(
        hn_code_session::re_exports::ToolCallId::from_bytes([1; 16]),
        None,
        1024,
    ));
    send(db.read_scripts(turn, None, 1024));
    send(db.store_manifest(turn));
    send(db.tool_call(hn_code_session::re_exports::ToolCallId::from_bytes([1; 16])));
    send(db.user_message(turn));
    send(db.approval(approval));
    send(db.stop_targets(item));
    send(db.idempotency(IdempotencyRef {
        actor_key: ActorKey::from_bytes([0; 32]),
        key: IdempotencyKey::from_bytes([0; 16]),
    }));
    send(db.blob_authorised(digest));
    send(db.blob(digest));
    send(db.close_clean(lease));
}

#[test]
fn a_lease_reports_what_acquire_gave() {
    let lease = Lease::new(ActorInstance::from_bytes([1; 16]), Fence::new(3), false);
    assert_eq!(lease.fence().get(), 3);
    assert!(!lease.prior_clean());
    assert_eq!(lease.instance().as_bytes(), &[1; 16]);
}

#[test]
fn genesis_writes_the_seeded_policy_and_title() {
    let mut seed = seed();
    seed.title = Some(hn_code_session::re_exports::Title::new("named").unwrap());
    seed.policy = Some(
        hn_code_session::re_exports::SetPolicy::new(
            Some(hn_code_session::re_exports::Mode::Plan),
            work_queue::ProfileChoice::Keep,
            work_queue::TimeoutChoice::Keep,
            Vec::new(),
        )
        .unwrap(),
    );
    let mut ids = crate::fixtures::Ids::default();
    let plan = Session::create(&seed, &mut ids).unwrap();
    let commit = plan.commit();
    assert!(
        commit.expected_head().is_none(),
        "the only commit without a head"
    );
    assert_eq!(commit.events().len(), 3);
    assert!(commit.events()[0].record.record().seq().is_first());
    assert_eq!(
        commit.summary().mode,
        hn_code_session::re_exports::Mode::Plan
    );
    assert_eq!(commit.summary().title.as_str(), "named");
    assert_eq!(
        commit.summary().title_origin,
        hn_code_session::TitleOrigin::User
    );
    assert_eq!(commit.summary().summary_version, 1);
    assert_eq!(commit.summary().policy_revision, 2);
    assert_eq!(seed.meta().project_id, seed.project_id);
}

#[test]
fn every_later_commit_expects_the_previous_head() {
    let mut harness = Harness::new();
    let head = *harness.session.head().unwrap();
    let item = harness.enqueue(crate::fixtures::turn_payload());
    assert_eq!(
        harness.session.head(),
        Some(&head),
        "a queue-only commit moves no head"
    );
    let claim = harness.turn_claim(item);
    let plan = harness.session.claim_turn(claim, &mut harness.ids).unwrap();
    assert_eq!(plan.commit().expected_head(), Some(&head));
    let turn_event = plan.commit().events()[0].turn_id;
    assert!(turn_event.is_some(), "the turn_id column is extracted");
    let record = plan.commit().events()[0].record.record();
    assert_eq!(record.prev_hash(), Some(head.hash()));
    assert_eq!(
        record.actor(),
        event_records::Actor::Device(match device() {
            Actor::Device(id) => id,
            Actor::Master => unreachable!(),
        })
    );
}

#[test]
fn text_fits_inline_up_to_the_limit_and_previews_cut_at_a_char_boundary() {
    let exact = "a".repeat(MAX_INLINE_TEXT_BYTES);
    assert!(matches!(
        place_text(&exact),
        ContentPlacement::Inline(Content::Inline(_))
    ));
    let over = "a".repeat(MAX_INLINE_TEXT_BYTES + 1);
    let ContentPlacement::NeedsBlob { preview } = place_text(&over) else {
        panic!("over the limit needs a blob");
    };
    assert_eq!(preview.len(), MAX_CONTENT_PREVIEW_BYTES);

    let args = "a".repeat(MAX_ARGS_INLINE_BYTES);
    assert!(matches!(
        place_args(&args),
        ContentPlacement::Inline(ArgsContent::Inline(_))
    ));
    let over = "a".repeat(MAX_ARGS_INLINE_BYTES + 1);
    assert!(matches!(
        place_args(&over),
        ContentPlacement::NeedsBlob { .. }
    ));

    let wide = "é".repeat(MAX_CONTENT_PREVIEW_BYTES);
    let preview = content_preview(&wide);
    assert!(preview.len() <= MAX_CONTENT_PREVIEW_BYTES);
    assert!(preview.as_str().chars().all(|character| character == 'é'));
}

fn blob_ref(digest: BlobDigest, size: u64) -> event_records::BlobRef {
    event_records::BlobRef {
        digest,
        size,
        media_type: event_records::MediaType::new("text/plain").unwrap(),
    }
}

#[test]
fn resolving_a_message_fills_in_blob_metadata() {
    let body = BlobDigest::of(b"body");
    let file = BlobDigest::of(b"file");
    let content = MessageContent::blob(
        body,
        ContentPreview::new("bo").unwrap(),
        4,
        work_queue::UploadMediaType::new("text/plain").unwrap(),
    )
    .unwrap();
    let attachment = Attachment {
        digest: file,
        name: AttachmentName::new("a.txt").unwrap(),
        size: 4,
        media_type: work_queue::UploadMediaType::new("application/octet-stream").unwrap(),
    };
    let message = TurnMessage::new(content, vec![attachment]).unwrap();
    let found = |digest: &BlobDigest| Some(blob_ref(*digest, 4));
    ResolvedMessage::resolve(&message, &found).unwrap();

    let none = |_: &BlobDigest| None;
    let error = ResolvedMessage::resolve(&message, &none).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::NotFound {
            entity: hn_code_session::SessionEntity::Blob
        }
    );

    let wrong_size = |digest: &BlobDigest| Some(blob_ref(*digest, 5));
    let error = ResolvedMessage::resolve(&message, &wrong_size).unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Corrupt { .. }));
}

fn turn_record(harness: &mut Harness) -> TurnRecord {
    let (_, turn) = harness.finished_turn();
    harness.rows.turns[&turn].clone()
}

fn message_record(turn: &TurnRecord, text: &str) -> MessageRecord {
    MessageRecord {
        message_id: MessageId::from_bytes([1; 16]),
        turn_id: turn.turn_id,
        item_id: turn.item_id,
        origin: MessageOrigin::User,
        before_round: 0,
        content: Content::Inline(BoundedText::new(text).unwrap()),
        attachments: Vec::new(),
        seq: EventSeq::FIRST,
    }
}

fn block_record(turn: &TurnRecord, kind: BlockKind, state: BlockState, text: &str) -> BlockRecord {
    BlockRecord {
        block_id: BlockId::from_bytes([1; 16]),
        turn_id: turn.turn_id,
        round: 1,
        ordinal: 0,
        kind,
        state,
        partial: false,
        content: Some(Content::Inline(BoundedText::new(text).unwrap())),
        started_seq: EventSeq::FIRST,
        ended_seq: None,
    }
}

#[test]
fn a_branch_view_reads_newest_first_and_stops_at_the_budget() {
    let mut harness = Harness::new();
    let oldest = turn_record(&mut harness);
    let middle = turn_record(&mut harness);
    let newest = turn_record(&mut harness);
    let branch_turn = |turn: &TurnRecord, text: &str| BranchTurn {
        turn: turn.clone(),
        messages: vec![message_record(turn, text)],
        blocks: Vec::new(),
        tool_calls: Vec::new(),
        rounds: Vec::new(),
    };
    let mut builder = BranchViewBuilder::new(BranchLimits {
        max_turns: 512,
        max_bytes: 10,
        include_thinking: false,
        current: None,
    });
    assert_eq!(
        builder.push(branch_turn(&newest, "12345")),
        BudgetStep::Continue
    );
    assert_eq!(
        builder.push(branch_turn(&middle, "12345")),
        BudgetStep::Continue
    );
    assert_eq!(
        builder.push(branch_turn(&oldest, "1")),
        BudgetStep::Exhausted
    );
    let view = builder.finish();
    assert!(view.truncated);
    let order: Vec<_> = view.turns.iter().map(|turn| turn.turn.turn_id).collect();
    assert_eq!(order, [middle.turn_id, newest.turn_id], "root first");
}

#[test]
fn the_current_turn_stays_complete_over_budget() {
    let mut harness = Harness::new();
    let current = turn_record(&mut harness);
    let mut builder = BranchViewBuilder::new(BranchLimits {
        max_turns: 0,
        max_bytes: 1,
        include_thinking: false,
        current: Some(current.turn_id),
    });
    let turn = BranchTurn {
        turn: current.clone(),
        messages: vec![message_record(&current, "much longer than the budget")],
        blocks: Vec::new(),
        tool_calls: Vec::new(),
        rounds: Vec::new(),
    };
    assert_eq!(builder.push(turn), BudgetStep::Continue);
    assert_eq!(builder.finish().turns.len(), 1);
}

#[test]
fn inline_replay_state_counts_toward_the_branch_budget() {
    let mut harness = Harness::new();
    let older = turn_record(&mut harness);
    let newer = turn_record(&mut harness);
    let mut builder = BranchViewBuilder::new(BranchLimits {
        max_turns: 512,
        max_bytes: 10,
        include_thinking: false,
        current: None,
    });
    let replay = |body| RoundRecord {
        finish_reason: None,
        round: 1,
        intent_count: 0,
        admission: None,
        replay: Some(ReplayContent {
            format: BoundedText::new("openrouter.reasoning_details.v1").unwrap(),
            body,
        }),
    };
    let blob = BlobRef {
        digest: BlobDigest::of(b"[]"),
        size: 1_000,
        media_type: MediaType::new(REPLAY_MEDIA_TYPE).unwrap(),
    };
    let newest = BranchTurn {
        turn: newer.clone(),
        messages: Vec::new(),
        blocks: Vec::new(),
        tool_calls: Vec::new(),
        rounds: vec![
            replay(ReplayBody::Blob(blob)),
            RoundRecord {
                finish_reason: None,
                round: 2,
                intent_count: 0,
                admission: None,
                replay: None,
            },
        ],
    };
    assert_eq!(
        builder.push(newest),
        BudgetStep::Continue,
        "a blob is not inline"
    );
    let inline = BranchTurn {
        turn: older.clone(),
        messages: Vec::new(),
        blocks: Vec::new(),
        tool_calls: Vec::new(),
        rounds: vec![replay(ReplayBody::Inline(
            BoundedText::new("[\"eleven b\"]").unwrap(),
        ))],
    };
    assert_eq!(builder.push(inline), BudgetStep::Exhausted);
    let view = builder.finish();
    assert!(view.truncated);
    assert_eq!(view.turns.len(), 1);
    assert_eq!(view.turns[0].rounds.len(), 2);
}

#[test]
fn a_branch_view_keeps_completed_blocks_and_thinking_only_on_request() {
    let mut harness = Harness::new();
    let turn = turn_record(&mut harness);
    let blocks = vec![
        block_record(&turn, BlockKind::Text, BlockState::Completed, "text"),
        block_record(&turn, BlockKind::Thinking, BlockState::Completed, "thought"),
        block_record(&turn, BlockKind::Text, BlockState::Aborted, "aborted"),
    ];
    let view = |include_thinking| {
        let mut builder = BranchViewBuilder::new(BranchLimits {
            max_turns: 512,
            max_bytes: 1000,
            include_thinking,
            current: None,
        });
        builder.push(BranchTurn {
            turn: turn.clone(),
            messages: Vec::new(),
            blocks: blocks.clone(),
            tool_calls: Vec::new(),
            rounds: Vec::new(),
        });
        builder.finish()
    };
    assert_eq!(view(false).turns[0].blocks.len(), 1);
    assert_eq!(view(true).turns[0].blocks.len(), 2);
}

fn digest_of(text: &str) -> hn_code_session::re_exports::CommandDigest {
    let mut builder = CommandDigestBuilder::new("test");
    builder.text(text);
    builder.finish()
}

fn idempotency_record() -> IdempotencyRecord {
    IdempotencyRecord {
        reference: IdempotencyRef {
            actor_key: ActorKey::of(device(), master_id()),
            key: IdempotencyKey::from_bytes([1; 16]),
        },
        command_kind: CommandKindText::Queue(CommandKind::Enqueue),
        digest: digest_of("a"),
        item_id: None,
        outcome: IdempotencyOutcome::new(vec![1, 2]).unwrap(),
        created_at: at(1),
    }
}

#[test]
fn the_same_key_replays_and_another_command_conflicts() {
    let record = idempotency_record();
    assert_eq!(
        check_idempotency(None, &digest_of("a")).unwrap(),
        IdempotencyStatus::New
    );
    assert_eq!(
        check_idempotency(Some(&record), &digest_of("a")).unwrap(),
        IdempotencyStatus::Replay(&record.outcome)
    );
    let error = check_idempotency(Some(&record), &digest_of("b")).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::IdempotencyConflict);
}

#[test]
fn actor_keys_use_the_device_id_or_the_master_id() {
    let master = ActorKey::of(Actor::Master, master_id());
    assert_eq!(master.as_bytes(), master_id().as_bytes());
    assert_ne!(ActorKey::of(device(), master_id()), master);
}

#[test]
fn an_oversized_outcome_is_refused() {
    IdempotencyOutcome::new(vec![0; 4096]).unwrap();
    let error = IdempotencyOutcome::new(vec![0; 4097]).unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::InvalidValue { .. }));
}

#[test]
fn the_idempotency_row_travels_in_the_commands_commit() {
    let mut harness = Harness::new();
    let item = harness.item_id();
    let by = harness.by();
    let title = hn_code_session::re_exports::Title::new("t").unwrap();
    let record = idempotency_record();
    let plan = harness
        .session
        .set_title(item, title, by, Some(record.clone()), &mut harness.ids)
        .unwrap();
    assert_eq!(plan.commit().idempotency(), Some(&record));
    assert_eq!(
        CommandKindText::RespondApproval.as_str(),
        "respond_approval"
    );
    assert_eq!(
        CommandKindText::Queue(CommandKind::Stop).as_str(),
        CommandKind::Stop.as_str()
    );
}
