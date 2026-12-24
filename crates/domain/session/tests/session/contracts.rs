//! Port object safety, auto traits, content limits and idempotency.

use std::path::Path;

use event_records::{ArgsContent, Content};
use hn_code_session::{
    ActorInstance, ActorKey, CommandKindText, CommitReceipt, ContentPlacement, ContextLimits,
    ErrorKind, EventPage, Fence, IdempotencyOutcome, IdempotencyRecord, IdempotencyRef,
    IdempotencyStatus, Lease, MAX_ARGS_INLINE_BYTES, MAX_CONTENT_PREVIEW_BYTES,
    MAX_INLINE_TEXT_BYTES, OpenMode, PlannedCommit, QueueRead, ResolvedMessage, Session,
    SessionCommit, SessionDb, SessionSnapshot, SessionStore, SessionSummary, ThinkingRead,
    check_idempotency, content_preview, place_args, place_text,
    re_exports::{Actor, BlobDigest, CommandKind, EventSeq, IdempotencyKey, ItemId},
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
    assert_send_sync::<hn_code_session::ContextRead>();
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
    let limits = ContextLimits {
        max_bytes: 1,
        thinking: ThinkingRead::Skip,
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
    send(db.read_context(turn, limits));
    send(db.read_turn(turn));
    send(db.read_children(
        hn_code_session::re_exports::ToolCallId::from_bytes([1; 16]),
        None,
        1024,
    ));
    send(db.read_scripts(turn, None, 1024));
    send(db.store_manifest(turn));
    send(db.seen_files(turn));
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
    for (kind, text) in [
        (CommandKindText::RespondApproval, "respond_approval"),
        (CommandKindText::DecidePlan, "decide_plan"),
        (
            CommandKindText::Queue(CommandKind::Stop),
            CommandKind::Stop.as_str(),
        ),
    ] {
        assert_eq!(kind.as_str(), text);
        assert_eq!(text.parse::<CommandKindText>().unwrap(), kind);
    }
}
