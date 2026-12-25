//! Durable events plus ephemeral deltas, snapshots, gaps, resets and resume.

use std::sync::Arc;
use std::time::Duration;

use event_records::{
    ActiveBranchSet, BlobRef, BlockAbortReason, BlockAborted, BlockCompleted, BlockKind,
    BoundedText, BranchCause, Content, ExtList, FailureClass, MediaType, TurnFinished, TurnOutcome,
    Usage, re_exports::BlobDigest,
};
use hn_code_client_state::view::{
    BlockKind as ViewBlockKind, BlockState, ClientEvent, ContentView,
    FailureClass as ViewFailureClass, Mode, OpenBlock, SessionChange, SessionStatus as ViewStatus,
    StreamState, SyncState, TranscriptEntry, TurnOutcome as ViewOutcome, TurnState,
};
use hn_code_client_state::{Effect, TransportEvent};
use id_base::{BlockId, ItemId, TurnId};
use protocol::{
    Archived, Availability, BlockDelta, BlockSnapshot, ClientBody, DeltaGap, EndReason, GapTarget,
    Live, ResetReason, ServerBody, SessionEvents, SessionFlags, SessionStatus, SessionStatusPush,
    SubId, SubscriptionEnded, SubscriptionReset, TurnPhase, TurnProgress, WireEvent, WireEventHash,
};

use crate::common::{
    Chain, Harness, SESSION, TEXT_BLOCK, THINKING_BLOCK, TURN, block_started, events, master,
    open_block_events, sends, session_changes, turn_started, user_message,
};

fn feed(harness: &mut Harness, sub: SubId, events: Vec<WireEvent>) -> Vec<Effect> {
    harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }))
}

fn streaming() -> (Harness, SubId, Chain) {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    let events = open_block_events(&mut chain);
    feed(&mut harness, sub, events);
    (harness, sub, chain)
}

fn delta(seq: u32, text: &str) -> ServerBody {
    ServerBody::BlockDelta(BlockDelta {
        block_id: TEXT_BLOCK,
        delta_seq: seq,
        text: text.to_owned(),
    })
}

fn snapshot(upto: u32, omitted: u64, text: &str) -> ServerBody {
    ServerBody::BlockSnapshot(BlockSnapshot {
        turn_id: TURN,
        block_id: TEXT_BLOCK,
        block_kind: protocol::BlockKind::TEXT,
        upto_delta_seq: upto,
        omitted_prefix_bytes: omitted,
        text: text.to_owned(),
    })
}

fn gap() -> ServerBody {
    ServerBody::DeltaGap(DeltaGap {
        target: GapTarget::Block(TEXT_BLOCK),
    })
}

fn completed(block: BlockId, content: Content, partial: bool) -> event_records::EventBody {
    BlockCompleted {
        turn_id: TURN,
        block_id: block,
        content,
        partial,
        ext: ExtList::empty(),
    }
    .into()
}

fn turn_finished(turn: TurnId, outcome: TurnOutcome) -> event_records::EventBody {
    TurnFinished {
        turn_id: turn,
        outcome,
        cut: None,
        failure_class: None,
        message: None,
        provider_detail: None,
        stop_item_id: None,
        effects: None,
        interrupt_reason: None,
        cleanup_incomplete: false,
        rounds: 1,
        usage: Usage {
            input: 10,
            output: 5,
            ..Usage::default()
        },
        active_ms: 7,
        wall_ms: 9,
        changes: None,
        ext: ExtList::empty(),
    }
    .into()
}

fn overlay(harness: &Harness) -> OpenBlock {
    let view = harness.session_view();
    let block = view.turn(TURN).unwrap().block(TEXT_BLOCK).unwrap();
    match &block.state {
        BlockState::Open(open) => open.clone(),
        other => panic!("open block, got {other:?}"),
    }
}

#[test]
fn a_snapshot_shares_every_turn_that_did_not_change() {
    let (mut harness, sub, mut chain) = streaming();
    let next = TurnId::from_bytes([40; 16]);
    let started = chain.event(turn_started(next, Some(TURN), None));
    feed(&mut harness, sub, vec![started]);
    let before = harness.session_view();
    harness.push(sub, delta(1, "more"));
    let after = harness.session_view();
    // UIs cache per turn by `Arc` identity.
    assert!(!Arc::ptr_eq(&before.turns[0], &after.turns[0]));
    assert!(Arc::ptr_eq(&before.turns[1], &after.turns[1]));
}

#[test]
fn replay_builds_turns_with_user_message_and_blocks() {
    let (mut harness, sub, mut chain) = streaming();
    let thinking = chain.event(block_started(THINKING_BLOCK, BlockKind::Thinking, 1));
    feed(&mut harness, sub, vec![thinking]);
    let view = harness.session_view();
    assert_eq!(view.project, Some(crate::common::PROJECT));
    assert_eq!(view.mode, Mode::Agent);
    assert_eq!(view.active_leaf, Some(TURN));
    assert_eq!(view.active_path, [TURN]);
    let turn = view.turn(TURN).unwrap();
    assert_eq!(turn.model, "gpt");
    let TranscriptEntry::User(user) = &turn.entries[0] else {
        panic!("user message first");
    };
    assert_eq!(user.content, ContentView::Inline(String::from("hello")));
    let TranscriptEntry::Block(text) = &turn.entries[1] else {
        panic!("text block");
    };
    assert_eq!(text.kind, ViewBlockKind::Text);
    let TranscriptEntry::Block(thinking) = &turn.entries[2] else {
        panic!("thinking block");
    };
    assert_eq!(thinking.kind, ViewBlockKind::Thinking);
}

#[test]
fn snapshot_followed_by_deltas_appends_past_its_position() {
    let (mut harness, sub, _) = streaming();
    let effects = harness.push(sub, snapshot(5, 100, "tail"));
    assert!(matches!(
        session_changes(&effects).as_slice(),
        [SessionChange::BlockSnapshot { .. }]
    ));
    // Deltas already in the snapshot are skipped.
    let stale = harness.push(sub, delta(5, "dup"));
    assert!(session_changes(&stale).is_empty());
    let effects = harness.push(sub, delta(6, " more"));
    assert!(matches!(
        session_changes(&effects).as_slice(),
        [SessionChange::BlockDelta { delta_seq: 6, text, .. }] if text == " more"
    ));
    let open = overlay(&harness);
    assert_eq!(open.text, "tail more");
    assert_eq!(open.omitted_prefix_bytes, 100);
    assert_eq!(open.last_delta_seq, 6);
    assert_eq!(open.stream, StreamState::Live);
}

#[test]
fn deltas_from_one_build_the_overlay() {
    let (mut harness, sub, _) = streaming();
    harness.push(sub, delta(1, "a"));
    harness.push(sub, delta(2, "b"));
    assert_eq!(overlay(&harness).text, "ab");
}

#[test]
fn coalesced_delta_with_a_forward_seq_is_appended() {
    let (mut harness, sub, _) = streaming();
    harness.push(sub, delta(1, "a"));
    harness.push(sub, delta(4, "bcd"));
    harness.push(sub, delta(5, "e"));
    assert_eq!(overlay(&harness).text, "abcde");
}

#[test]
fn delta_gap_freezes_the_overlay_until_a_snapshot() {
    let (mut harness, sub, _) = streaming();
    harness.push(sub, delta(1, "seen"));
    let effects = harness.push(sub, gap());
    assert!(matches!(
        session_changes(&effects).as_slice(),
        [SessionChange::BlockFrozen { .. }]
    ));
    // Frozen: later deltas cannot be placed.
    let dropped = harness.push(sub, delta(9, "lost"));
    assert!(session_changes(&dropped).is_empty());
    let frozen = overlay(&harness);
    assert_eq!(frozen.text, "seen");
    assert_eq!(frozen.stream, StreamState::Frozen);
    // The snapshot thaws it; the stream continues past its position.
    harness.push(sub, snapshot(9, 0, "seen lost"));
    harness.push(sub, delta(10, "!"));
    let open = overlay(&harness);
    assert_eq!(open.text, "seen lost!");
    assert_eq!(open.stream, StreamState::Live);
}

#[test]
fn delta_gap_ends_at_the_durable_completion_without_a_snapshot() {
    let (mut harness, sub, mut chain) = streaming();
    harness.push(sub, delta(1, "partial"));
    harness.push(sub, gap());
    let done = chain.event(completed(
        TEXT_BLOCK,
        Content::Inline("the whole text".try_into().unwrap()),
        false,
    ));
    let effects = feed(&mut harness, sub, vec![done]);
    assert!(
        session_changes(&effects)
            .iter()
            .any(|change| matches!(change, SessionChange::BlockCompleted { .. }))
    );
    let view = harness.session_view();
    let block = view.turn(TURN).unwrap().block(TEXT_BLOCK).unwrap();
    assert_eq!(
        block.state,
        BlockState::Completed {
            content: ContentView::Inline(String::from("the whole text")),
            partial: false,
        }
    );
    // A late delta cannot touch a completed block.
    assert!(session_changes(&harness.push(sub, delta(2, "late"))).is_empty());
}

#[test]
fn stale_snapshot_does_not_rewind_a_live_overlay() {
    let (mut harness, sub, _) = streaming();
    harness.push(sub, delta(3, "abc"));
    let effects = harness.push(sub, snapshot(2, 0, "ab"));
    assert!(session_changes(&effects).is_empty());
    assert_eq!(overlay(&harness).text, "abc");
}

#[test]
fn durable_blob_completion_renders_the_preview() {
    let (mut harness, sub, mut chain) = streaming();
    let blob = BlobRef {
        digest: BlobDigest::of(b"long reply"),
        size: 1_048_576,
        media_type: MediaType::new("text/markdown").unwrap(),
    };
    let done = chain.event(completed(
        TEXT_BLOCK,
        Content::Blob {
            blob,
            preview: "long".try_into().unwrap(),
        },
        false,
    ));
    feed(&mut harness, sub, vec![done]);
    let view = harness.session_view();
    let BlockState::Completed {
        content: ContentView::Blob { blob, preview },
        ..
    } = &view.turn(TURN).unwrap().block(TEXT_BLOCK).unwrap().state
    else {
        panic!("blob content");
    };
    assert_eq!(preview, "long");
    assert_eq!(blob.size, 1_048_576);
    assert_eq!(blob.digest, BlobDigest::of(b"long reply"));
}

#[test]
fn aborted_block_and_finished_turn_project() {
    let (mut harness, sub, mut chain) = streaming();
    let aborted = chain.event(
        BlockAborted {
            turn_id: TURN,
            block_id: TEXT_BLOCK,
            reason: BlockAbortReason::Interrupted,
            ext: ExtList::empty(),
        }
        .into(),
    );
    let finished = chain.event(turn_finished(TURN, TurnOutcome::Interrupted));
    let effects = feed(&mut harness, sub, vec![aborted, finished]);
    assert!(session_changes(&effects).iter().any(|change| matches!(
        change,
        SessionChange::TurnFinished {
            outcome: ViewOutcome::Interrupted,
            ..
        }
    )));
    let view = harness.session_view();
    let turn = view.turn(TURN).unwrap();
    let TurnState::Finished(finish) = &turn.state else {
        panic!("finished");
    };
    assert_eq!(finish.rounds, 1);
    assert_eq!(turn.usage.input, 10);
    assert!(matches!(
        turn.block(TEXT_BLOCK).unwrap().state,
        BlockState::Aborted { .. }
    ));
}

#[test]
fn a_failed_turn_projects_its_class_message_and_provider_detail() {
    let (mut harness, sub, mut chain) = streaming();
    let aborted = chain.event(
        BlockAborted {
            turn_id: TURN,
            block_id: TEXT_BLOCK,
            reason: BlockAbortReason::ProviderError,
            ext: ExtList::empty(),
        }
        .into(),
    );
    let event_records::EventBody::TurnFinished(mut body) = turn_finished(TURN, TurnOutcome::Failed)
    else {
        panic!("turn finished");
    };
    body.failure_class = Some(FailureClass::ProviderModelUnavailable);
    body.message = Some(BoundedText::new("no allowed endpoint").unwrap());
    body.provider_detail = Some(BoundedText::new("0 endpoints available").unwrap());
    let finished = chain.event(event_records::EventBody::TurnFinished(body));
    feed(&mut harness, sub, vec![aborted, finished]);
    let view = harness.session_view();
    let TurnState::Finished(finish) = &view.turn(TURN).unwrap().state else {
        panic!("finished");
    };
    assert_eq!(
        finish.failure_class,
        Some(ViewFailureClass::ProviderModelUnavailable)
    );
    assert_eq!(finish.message.as_deref(), Some("no allowed endpoint"));
    assert_eq!(
        finish.provider_detail.as_deref(),
        Some("0 endpoints available")
    );
}

#[test]
fn delta_for_a_block_the_chain_never_started_is_a_violation() {
    let (mut harness, sub, _) = streaming();
    let effects = harness.push(
        sub,
        ServerBody::BlockDelta(BlockDelta {
            block_id: BlockId::from_bytes([99; 16]),
            delta_seq: 1,
            text: String::from("x"),
        }),
    );
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::Protocol { .. }))
    );
}

#[test]
fn status_and_progress_are_shown_as_received() {
    let (mut harness, sub, _) = streaming();
    let effects = harness.push(
        sub,
        ServerBody::SessionStatusPush(SessionStatusPush {
            status: SessionStatus::new(99),
            flags: SessionFlags {
                archived: Archived::Yes,
                unavailable: Availability::Ok,
            },
            head_seq: 12,
            oldest_approval: None,
            waiting_plan: None,
            open_choice: None,
            pending_approvals: 0,
        }),
    );
    assert!(matches!(
        session_changes(&effects).as_slice(),
        [SessionChange::Status(ViewStatus::Unknown(99))]
    ));
    assert_eq!(ViewStatus::Unknown(99).wire_name(), "unknown");
    let view = harness.session_view();
    assert!(view.archived);
    assert_eq!(view.server_head_seq, 12);

    harness.push(
        sub,
        ServerBody::TurnProgress(TurnProgress {
            ahead: None,
            turn_id: TURN,
            phase: TurnPhase::STREAMING,
            round: 2,
        }),
    );
    let view = harness.session_view();
    assert!(matches!(
        view.turn(TURN).unwrap().state,
        TurnState::Running { round: 2, .. }
    ));
}

#[test]
fn branch_start_moves_the_leaf_only_through_active_branch_set() {
    let (mut harness, sub, mut chain) = streaming();
    let sibling = TurnId::from_bytes([40; 16]);
    let events = vec![
        chain.event(completed(
            TEXT_BLOCK,
            Content::Inline("done".try_into().unwrap()),
            false,
        )),
        chain.event(turn_finished(TURN, TurnOutcome::Completed)),
        // A child of the leaf extends the path.
        chain.event(turn_started(sibling, Some(TURN), None)),
        chain.event(user_message(sibling, "next")),
        chain.event(turn_finished(sibling, TurnOutcome::Completed)),
    ];
    feed(&mut harness, sub, events);
    assert_eq!(harness.session_view().active_path, [TURN, sibling]);

    // A regenerate is a sibling: the leaf waits for its explicit event.
    let regen = TurnId::from_bytes([41; 16]);
    let started = chain.event(turn_started(regen, Some(TURN), Some(sibling)));
    feed(&mut harness, sub, vec![started]);
    assert_eq!(harness.session_view().active_leaf, Some(sibling));
    let set = chain.event(
        ActiveBranchSet {
            leaf_turn_id: regen,
            item_id: Some(ItemId::from_bytes([1; 16])),
            cause: BranchCause::BranchStarted,
            ext: ExtList::empty(),
        }
        .into(),
    );
    feed(&mut harness, sub, vec![set]);
    let view = harness.session_view();
    assert_eq!(view.active_path, [TURN, regen]);
    assert_eq!(view.turns.len(), 3, "the other branch stays browsable");
    assert_eq!(view.active_turns().count(), 2);
}

fn session_subscribe(effects: &[Effect]) -> (protocol::Corr, SubId, protocol::SubscribeSession) {
    sends(effects)
        .iter()
        .find_map(|frame| match frame.body {
            ClientBody::SubscribeSession(body) => Some((frame.parts.corr, frame.parts.sub, body)),
            _ => None,
        })
        .expect("a session subscribe was sent")
}

#[test]
fn reset_followed_by_gapless_resume_from_the_own_cursor() {
    let (mut harness, sub, mut chain) = streaming();
    harness.push(sub, delta(1, "live"));
    let head_before = harness.session_view().head_seq;
    let effects = harness.push(
        sub,
        ServerBody::SubscriptionReset(SubscriptionReset {
            reason: ResetReason::LAGGED,
            // Advisory, and deliberately wrong here: the client keeps its own cursor.
            resume_from: 999,
        }),
    );
    let (corr, new_sub, subscribe) = session_subscribe(&effects);
    assert_ne!(new_sub, sub, "the old id is dead");
    assert_eq!(subscribe.session_id, SESSION);
    assert_eq!(subscribe.from.after_seq, head_before);
    let head_hash = subscribe.from.after_hash.expect("hash of the cursor");
    assert_ne!(head_hash, WireEventHash::from_bytes([0; 32]));
    assert_eq!(harness.session_view().sync, SyncState::CatchingUp);
    assert_eq!(overlay(&harness).stream, StreamState::Frozen);

    // Frames of the dead sub are ignored, not fed to the chain.
    let stale = harness.push(sub, delta(2, "stale"));
    assert!(events(&stale).is_empty());

    harness.reply(
        corr,
        ServerBody::Subscribed(protocol::Subscribed {
            head: protocol::SubHead::Session {
                head_seq: head_before + 1,
                head_hash: None,
                status: SessionStatus::RUNNING,
            },
        }),
    );
    let next = chain.event(completed(
        TEXT_BLOCK,
        Content::Inline("live and whole".try_into().unwrap()),
        false,
    ));
    let effects = feed(&mut harness, new_sub, vec![next]);
    assert!(
        events(&effects)
            .iter()
            .all(|event| !matches!(event, ClientEvent::IntegrityFailed { .. }))
    );
    let effects = harness.push(
        new_sub,
        ServerBody::Live(Live {
            next: head_before + 2,
        }),
    );
    assert!(
        session_changes(&effects)
            .iter()
            .any(|change| matches!(change, SessionChange::CaughtUp))
    );
    assert_eq!(harness.session_view().head_seq, head_before + 1);
}

#[test]
fn reconnect_resubscribes_from_the_cursor_and_snapshot_thaws_the_block() {
    let (mut harness, _, _) = streaming();
    let head = harness.session_view().head_seq;
    harness.transport(TransportEvent::Closed);
    assert_eq!(harness.session_view().sync, SyncState::Detached);
    assert_eq!(overlay(&harness).stream, StreamState::Frozen);
    harness.advance(Duration::from_secs(60));
    let effects = harness.connect_ready();
    let (corr, sub, subscribe) = session_subscribe(&effects);
    assert_eq!(subscribe.from.after_seq, head);
    harness.reply(
        corr,
        ServerBody::Subscribed(protocol::Subscribed {
            head: protocol::SubHead::Session {
                head_seq: head,
                head_hash: None,
                status: SessionStatus::RUNNING,
            },
        }),
    );
    harness.push(sub, ServerBody::Live(Live { next: head + 1 }));
    harness.push(sub, snapshot(7, 0, "caught up"));
    harness.push(sub, delta(8, "!"));
    let open = overlay(&harness);
    assert_eq!(open.text, "caught up!");
    assert_eq!(open.stream, StreamState::Live);
}

#[test]
fn replay_only_session_stops_after_replay_complete_and_is_not_resubscribed() {
    let (mut harness, sub, _) = streaming();
    let effects = harness.push(
        sub,
        ServerBody::SubscriptionEnded(SubscriptionEnded {
            reason: EndReason::REPLAY_COMPLETE,
        }),
    );
    assert!(sends(&effects).is_empty());
    assert_eq!(harness.session_view().sync, SyncState::Detached);
    assert_eq!(harness.session_view().turns.len(), 1);
}

#[test]
fn target_gone_ends_the_session_for_good() {
    let (mut harness, sub, _) = streaming();
    let effects = harness.push(
        sub,
        ServerBody::SubscriptionEnded(SubscriptionEnded {
            reason: EndReason::TARGET_GONE,
        }),
    );
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionGone { .. }))
    );
    assert!(sends(&effects).is_empty());
}

#[test]
fn close_session_unsubscribes_and_late_frames_are_stale() {
    let (mut harness, sub, _) = streaming();
    let (_, effects) = harness.intent(hn_code_client_state::view::Intent::CloseSession(
        crate::common::qsession(),
    ));
    assert!(sends(&effects).iter().any(|frame| matches!(
        frame.body,
        ClientBody::Unsubscribe(protocol::Unsubscribe { target_sub }) if target_sub == sub
    )));
    assert!(harness.state.session(crate::common::qsession()).is_none());
    assert!(events(&harness.push(sub, delta(1, "late"))).is_empty());
}

#[test]
fn push_for_a_subscription_never_opened_is_a_violation() {
    let (mut harness, _, _) = streaming();
    let effects = harness.push(SubId(777), delta(1, "x"));
    assert!(events(&effects).iter().any(|event| matches!(
        event,
        ClientEvent::Protocol { master: found, .. } if *found == master()
    )));
}

#[test]
fn snapshots_share_finished_turns_structurally() {
    let (mut harness, sub, mut chain) = streaming();
    let events = vec![
        chain.event(completed(
            TEXT_BLOCK,
            Content::Inline("done".try_into().unwrap()),
            false,
        )),
        chain.event(turn_finished(TURN, TurnOutcome::Completed)),
    ];
    feed(&mut harness, sub, events);
    let before = harness.session_view();
    let next = TurnId::from_bytes([42; 16]);
    let more = chain.event(turn_started(next, Some(TURN), None));
    feed(&mut harness, sub, vec![more]);
    let after = harness.session_view();
    assert!(std::sync::Arc::ptr_eq(&before.turns[0], &after.turns[0]));
    assert_eq!(before.turns.len(), 1, "an old snapshot does not change");
}

#[test]
fn work_status_keeps_the_phase_timestamp_until_the_phase_or_round_changes() {
    use std::sync::{Arc, Mutex};

    use event_records::re_exports::Timestamp;
    use hn_code_client_state::view::WorkStatus;

    struct TestClock(Arc<Mutex<Timestamp>>);
    impl hn_code_client_state::Clock for TestClock {
        fn now(&mut self) -> Result<Timestamp, hn_code_client_state::Error> {
            Ok(*self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner))
        }
    }

    let observed = Arc::new(Mutex::new(Timestamp::UNIX_EPOCH));
    let mut harness = Harness::new();
    harness.state = harness
        .state
        .with_clock(Box::new(TestClock(Arc::clone(&observed))));
    harness.add_master(None);
    harness.connect_ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    let records = open_block_events(&mut chain);
    feed(&mut harness, sub, records);
    let initial = harness.session_view();
    let work = WorkStatus::of(&initial).unwrap();
    assert_eq!(work.since, initial.turn(TURN).unwrap().started_at);
    assert_eq!(work.phase, None);

    let send_progress = |harness: &mut Harness, time: i64, phase, round| {
        *observed.lock().unwrap() = Timestamp::try_from(time).unwrap();
        harness.push(
            sub,
            ServerBody::TurnProgress(TurnProgress {
                ahead: (phase == TurnPhase::QUEUED_FOR_MODEL).then_some(2),
                turn_id: TURN,
                phase,
                round,
            }),
        );
        WorkStatus::of(&harness.session_view()).unwrap()
    };

    let first = send_progress(&mut harness, 100, TurnPhase::STREAMING, 1);
    let repeated = send_progress(&mut harness, 200, TurnPhase::STREAMING, 1);
    assert_eq!(first, repeated);
    assert_eq!(first.since.unix_millis(), 100);
    let next_round = send_progress(&mut harness, 300, TurnPhase::STREAMING, 2);
    assert_eq!(next_round.since.unix_millis(), 300);
    let queued = send_progress(&mut harness, 350, TurnPhase::QUEUED_FOR_MODEL, 2);
    assert_eq!(queued.ahead, Some(2));
    let running = send_progress(&mut harness, 360, TurnPhase::STREAMING, 2);
    assert_eq!(running.ahead, None);
    let unknown = send_progress(&mut harness, 400, TurnPhase::new(99), 2);
    assert_eq!(unknown.since.unix_millis(), 400);
    assert_eq!(
        unknown.phase,
        Some(hn_code_client_state::view::TurnPhase::Unknown(99))
    );
}

#[test]
fn a_finished_turn_shows_the_files_it_changed() {
    let (mut harness, sub, mut chain) = streaming();
    let path = "src/main.rs".try_into().unwrap();
    let mut body = turn_finished(TURN, TurnOutcome::Completed);
    let event_records::EventBody::TurnFinished(finished) = &mut body else {
        panic!("turn finished");
    };
    finished.changes = Some(event_records::DiffSummary {
        blob: crate::tool_events::blob(8),
        files: vec![event_records::DiffFile {
            path,
            change: event_records::FileChange::Modified,
            insertions: 2,
            deletions: 1,
        }]
        .try_into()
        .unwrap(),
        files_total: 1,
        insertions: 2,
        deletions: 1,
    });
    feed(&mut harness, sub, vec![chain.event(body)]);
    let view = harness.session_view();
    let TurnState::Finished(finish) = &view.turn(TURN).unwrap().state else {
        panic!("finished");
    };
    let changes = finish.changes.as_ref().unwrap();
    assert_eq!((changes.files_total, changes.insertions), (1, 2));
    assert_eq!(changes.files.first().unwrap().path, "src/main.rs");
}

#[test]
fn a_cut_off_turn_projects_what_cut_it() {
    let (mut harness, sub, mut chain) = streaming();
    let cut = event_records::ReplyCut::OutputLimit {
        output_tokens: 8_192,
        reasoning_tokens: 8_000,
        limit: event_records::OutputLimit::Provider,
    };
    let kept = chain.event(completed(
        TEXT_BLOCK,
        Content::Inline(BoundedText::new("half").unwrap()),
        false,
    ));
    let event_records::EventBody::TurnFinished(mut body) = turn_finished(TURN, TurnOutcome::CutOff)
    else {
        panic!("turn finished");
    };
    body.cut = Some(cut);
    let finished = chain.event(event_records::EventBody::TurnFinished(body));
    feed(&mut harness, sub, vec![kept, finished]);
    let view = harness.session_view();
    let TurnState::Finished(finish) = &view.turn(TURN).unwrap().state else {
        panic!("finished");
    };
    assert_eq!(finish.outcome, ViewOutcome::CutOff);
    assert_eq!(finish.outcome.wire_name(), "cut_off");
    assert_eq!(finish.cut, Some(cut));
}
