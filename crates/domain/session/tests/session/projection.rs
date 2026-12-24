//! The projector: rebuild equals incremental equals restored rows; unknown kinds; active path.

use event_records::{
    ArgsContent, BlockAbortReason, BoundedText, ChainLink, Content, EncodedRecord, EventFlags,
    EventKind, EventRecord, FinishReason, RecordMeta, ToolStatus,
};
use hn_code_session::{
    BlockAborted, BlockCompleted, CompletionPath, ErrorKind, PlanChoice, ProjectionChange,
    RootPlace, SessionState, ToolDecision, project,
    re_exports::{ChainHead, EventId, FailureClass, ItemId, PlanStart, Timestamp, TurnId},
    rebuild,
};
use proptest::prelude::*;
use work_queue::{ItemPayload, MessageContent, TurnMessage, TurnPayload};

use crate::{
    fixtures::{Harness, key, read_effects, turn_payload},
    roots::before,
};

/// Asserts all three ways of reaching the state agree with the live one.
pub fn assert_consistent(harness: &Harness) {
    let live = harness.session.state();
    let (rebuilt, head) = rebuild(key(), harness.log.iter()).unwrap();
    assert_eq!(&rebuilt, live, "rebuild == incremental");
    assert_eq!(head.as_ref(), harness.session.head());

    let snapshot = harness.rows.snapshot(&harness.session);
    let restored = SessionState::restore(&snapshot).unwrap();
    assert_eq!(&restored, live, "rows written from deltas == incremental");
    let turns = harness
        .session
        .state()
        .tree()
        .turns()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(turns, snapshot.turns);

    let summary = harness.session.summary().unwrap();
    assert_eq!(summary.active_leaf, harness.rows.active_leaf);
    assert_eq!(summary.policy_revision, harness.rows.policy_revision);
    assert_eq!(summary.head, *harness.session.head().unwrap());
}

fn assert_active_path(harness: &Harness) {
    let tree = harness.session.state().tree();
    let path = tree.active_path();
    let leaf = tree.active_leaf();
    assert_eq!(path.last().copied(), leaf);
    let mut previous = None;
    for (depth, turn) in path.iter().enumerate() {
        let node = tree.turn(*turn).unwrap();
        assert_eq!(node.parent_turn_id, previous, "the path follows parents");
        assert_eq!(
            node.depth as usize, depth,
            "depth is the distance from the root"
        );
        previous = Some(*turn);
    }
    // An independent walk over the rows the store would hold.
    let mut walked = Vec::new();
    let mut next = harness.rows.active_leaf;
    while let Some(turn) = next {
        walked.push(turn);
        next = harness.rows.turns[&turn].parent_turn_id;
    }
    walked.reverse();
    assert_eq!(walked, path);
}

/// One step of a random valid history.
#[derive(Clone, Debug)]
enum Step {
    Turn,
    Fail,
    Regenerate(usize),
    Edit(usize),
    Switch(usize),
    Rounds(u8),
    Approval(bool),
    SteerlessStop,
    Title,
    Summary(usize),
    MidSummary(u8, usize),
    /// A summary that fails, or that a crash interrupts.
    LostSummary(bool),
    Select(usize),
    /// Proposes `versions` plans, answers the last one and carries it out.
    Plan {
        versions: usize,
        start: Option<PlanStart>,
    },
}

fn start_choice() -> impl Strategy<Value = Option<PlanStart>> {
    prop_oneof![
        Just(None),
        Just(Some(PlanStart::Continue)),
        Just(Some(PlanStart::Fresh)),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => Just(Step::Turn),
        1 => Just(Step::Fail),
        1 => any::<usize>().prop_map(Step::Regenerate),
        1 => any::<usize>().prop_map(Step::Edit),
        1 => any::<usize>().prop_map(Step::Switch),
        1 => (1u8..4).prop_map(Step::Rounds),
        1 => any::<bool>().prop_map(Step::Approval),
        1 => Just(Step::SteerlessStop),
        1 => Just(Step::Title),
        3 => any::<usize>().prop_map(Step::Summary),
        2 => (0u8..3, any::<usize>()).prop_map(|(rounds, at)| Step::MidSummary(rounds, at)),
        1 => any::<bool>().prop_map(Step::LostSummary),
        2 => any::<usize>().prop_map(Step::Select),
        2 => (1usize..3, start_choice())
            .prop_map(|(versions, start)| Step::Plan { versions, start }),
    ]
}

fn pick(harness: &Harness, index: usize) -> Option<TurnId> {
    let turns: Vec<_> = harness
        .session
        .state()
        .tree()
        .turns()
        .map(|turn| turn.turn_id)
        .collect();
    if turns.is_empty() {
        None
    } else {
        Some(turns[index % turns.len()])
    }
}

fn edited() -> TurnMessage {
    TurnMessage::new(MessageContent::inline("edited").unwrap(), Vec::new()).unwrap()
}

fn run_rounds(harness: &mut Harness, item: ItemId, turn: TurnId, rounds: u8) {
    for n in 0..rounds {
        let round = harness.open_round(turn);
        let block_id = harness.fresh();
        let block = harness.open_block(turn, round, block_id);
        if n % 2 == 0 {
            harness.event(BlockCompleted {
                turn_id: turn,
                block_id: block,
                content: Content::Inline(BoundedText::new("text").unwrap()),
                partial: false,
            });
        } else {
            harness.event(BlockAborted {
                turn_id: turn,
                block_id: block,
                reason: BlockAbortReason::ProviderError,
            });
        }
        let id = harness.fresh();
        let call = harness.request_tool(turn, round, id, read_effects(), ToolDecision::AutoAllowed);
        harness.start_tool(turn, call, id);
        harness.finish_tool(turn, call, ToolStatus::Ok);
        harness.finish_parent(turn);
    }
    harness.complete(item, CompletionPath::Completed);
}

fn apply_step(harness: &mut Harness, step: Step) {
    match step {
        Step::Turn => {
            harness.finished_turn();
        }
        Step::Fail => {
            let (item, _) = harness.start_turn();
            harness.complete(
                item,
                CompletionPath::Failed {
                    class: FailureClass::ProviderUnavailable,
                    message: None,
                    detail: None,
                },
            );
        }
        Step::Regenerate(index) => {
            if let Some(turn) = pick(harness, index) {
                let item = harness.enqueue(ItemPayload::Turn(TurnPayload::Regenerate { turn }));
                harness.claim(item);
                harness.complete(item, CompletionPath::Completed);
            }
        }
        Step::Edit(index) => {
            if let Some(turn) = pick(harness, index) {
                let payload = ItemPayload::Turn(TurnPayload::EditAndResend {
                    turn,
                    message: edited(),
                });
                let item = harness.enqueue(payload);
                harness.claim(item);
                harness.complete(item, CompletionPath::Completed);
            }
        }
        Step::Switch(index) => {
            if let Some(leaf) = pick(harness, index) {
                let item =
                    harness.enqueue(ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf }));
                let at = harness.now();
                let plan = harness
                    .session
                    .apply_set_active_branch(item, at, &mut harness.ids)
                    .unwrap();
                let commit = harness.commit(plan);
                let write = commit
                    .queue()
                    .iter()
                    .find(|write| write.mutation.item().state().is_terminal())
                    .unwrap();
                let seq = commit.events()[0].record.record().seq();
                assert_eq!(write.terminal_seq, Some(seq), "claim_seq = terminal_seq");
                assert_eq!(commit.queue()[0].claim_seq, Some(seq));
            }
        }
        Step::Rounds(rounds) => {
            let (item, turn) = harness.start_turn();
            run_rounds(harness, item, turn, rounds);
        }
        Step::Approval(approve) => {
            let (item, turn) = harness.start_turn();
            let round = harness.open_round(turn);
            let id = harness.fresh();
            let approval = harness.pending_approval(turn, round, id);
            let decision = if approve {
                hn_code_session::ApprovalDecision::Approve { remember: None }
            } else {
                hn_code_session::ApprovalDecision::Deny { reason: None }
            };
            let by = harness.by();
            let plan = harness
                .session
                .respond_approval(approval, &decision, by, None, &mut harness.ids)
                .unwrap();
            harness.commit(plan);
            harness.complete(item, CompletionPath::Completed);
        }
        Step::SteerlessStop => {
            let (item, _) = harness.start_turn();
            let stop_item = harness.item_id();
            let by = harness.by();
            let plan = harness
                .session
                .stop(
                    stop_item,
                    work_queue::StopScope::RunningTurn,
                    by,
                    None,
                    &mut harness.ids,
                )
                .unwrap();
            harness.commit(plan);
            let completion = hn_code_session::Completion {
                item,
                path: CompletionPath::Stopped {
                    drain_timeout: false,
                },
                stop: Some(hn_code_session::StopOrigin {
                    stop_item,
                    by: by.by,
                }),
                open_blocks: Vec::new(),
                spools: Vec::new(),
                active_ms: 0,
                wall_ms: 0,
                changes: None,
                cleanup_incomplete: false,
                at: harness.now(),
            };
            let plan = harness
                .session
                .complete_turn(completion, &mut harness.ids)
                .unwrap();
            harness.commit(plan);
        }
        Step::Summary(choice) => {
            if let Some(leaf) = harness.session.state().tree().active_leaf() {
                harness.any_summary(RootPlace::AfterTurn(leaf), choice);
            }
        }
        Step::LostSummary(crash) => {
            if harness.session.state().tree().active_leaf().is_some() {
                harness.lost_summary(crash);
            }
        }
        Step::MidSummary(rounds, choice) => {
            let (item, turn) = harness.start_turn();
            harness.run_rounds(turn, rounds.into());
            harness.any_summary(before(turn, u32::from(rounds) + 1), choice);
            assert!(rounds == 0 || harness.rows.turns[&turn].exit.root.is_some());
            assert_consistent(harness);
            harness.run_rounds(turn, 1);
            harness.complete(item, CompletionPath::Completed);
        }
        Step::Select(choice) => harness.any_selection(choice),
        Step::Plan { versions, start } => {
            let plans: Vec<_> = (0..versions).map(|_| harness.plan_turn().1).collect();
            let plan = plans[versions - 1];
            assert_consistent(harness);
            let Some(start) = start else {
                let rejected = harness.answer(plan, PlanChoice::Reject).unwrap();
                harness.commit(rejected);
                return;
            };
            let item = harness.accept(plan, start);
            assert_consistent(harness);
            let turn = harness.claim(item);
            harness.run_rounds(turn, 1);
            harness.complete(item, CompletionPath::Completed);
        }
        Step::Title => {
            let by = harness.by();
            let item = harness.item_id();
            let title = hn_code_session::re_exports::Title::new("title").unwrap();
            let plan = harness
                .session
                .set_title(item, title, by, None, &mut harness.ids)
                .unwrap();
            harness.commit(plan);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn rebuild_equals_incremental_and_active_path_follows_parents(
        steps in proptest::collection::vec(step(), 0..24)
    ) {
        let mut harness = Harness::new();
        for step in steps {
            apply_step(&mut harness, step);
            assert_consistent(&harness);
            assert_active_path(&harness);
        }
    }

    #[test]
    fn a_state_mid_turn_restores_from_rows(rounds in 0u8..4, approval in any::<bool>()) {
        let mut harness = Harness::new();
        let (_, turn) = harness.start_turn();
        for n in 0..rounds {
            let round = harness.open_round(turn);
            harness.close_round(turn, round, FinishReason::ToolUse);
            let call = harness.request_tool(turn, round, n, read_effects(), ToolDecision::AutoAllowed);
            harness.start_tool(turn, call, n);
            assert_consistent(&harness);
            harness.finish_tool(turn, call, ToolStatus::Ok);
        }
        let round = harness.open_round(turn);
        harness.open_block(turn, round, 200);
        assert_consistent(&harness);
        if approval {
            let waiting = harness.pending_approval(turn, round, 100);
            assert_consistent(&harness);
            let at = harness.now();
            let plan = harness.session.time_out_approval(waiting, at, &mut harness.ids).unwrap();
            harness.commit(plan);
            assert_consistent(&harness);
        }
    }
}

#[test]
fn branching_regenerate_edit_and_switch_move_the_active_path() {
    let mut harness = Harness::new();
    let (_, a) = harness.finished_turn();
    let (_, b) = harness.finished_turn();
    let (_, c) = harness.finished_turn();
    let tree = |harness: &Harness| harness.session.state().tree().clone();
    assert_eq!(tree(&harness).active_path(), [a, b, c]);

    let item = harness.enqueue(ItemPayload::Turn(TurnPayload::Regenerate { turn: b }));
    let b2 = harness.claim(item);
    harness.complete(item, CompletionPath::Completed);
    assert_eq!(tree(&harness).active_path(), [a, b2]);
    assert_eq!(tree(&harness).siblings(b2), [b, b2]);
    assert_eq!(tree(&harness).turn(b2).unwrap().supersedes_turn_id, Some(b));

    let leaf_item = harness.enqueue(ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf: c }));
    let at = harness.now();
    let plan = harness
        .session
        .apply_set_active_branch(leaf_item, at, &mut harness.ids)
        .unwrap();
    harness.commit(plan);
    assert_eq!(tree(&harness).active_path(), [a, b, c]);

    // Editing the first message makes a second root.
    let payload = ItemPayload::Turn(TurnPayload::EditAndResend {
        turn: a,
        message: edited(),
    });
    let item = harness.enqueue(payload);
    let root2 = harness.claim(item);
    harness.complete(item, CompletionPath::Completed);
    assert_eq!(tree(&harness).active_path(), [root2]);
    assert_eq!(tree(&harness).turn(root2).unwrap().depth, 0);
    assert_eq!(tree(&harness).siblings(root2), [a, root2]);
    assert_consistent(&harness);

    // A plain turn continues the active leaf at claim time.
    let (_, next) = harness.finished_turn();
    assert_eq!(
        tree(&harness).turn(next).unwrap().parent_turn_id,
        Some(root2)
    );
}

#[test]
fn path_from_is_cut_at_max_turns_newest_first() {
    let mut harness = Harness::new();
    let (_, a) = harness.finished_turn();
    let (_, b) = harness.finished_turn();
    let (_, c) = harness.finished_turn();
    let tree = harness.session.state().tree();
    assert_eq!(tree.path_from(c, 2), [c, b]);
    assert_eq!(tree.path_from(c, 512), [c, b, a]);
    assert_eq!(
        tree.path_from(TurnId::from_bytes([99; 16]), 2),
        Vec::<TurnId>::new()
    );
}

fn test_record(harness: &Harness, flags: EventFlags) -> EncodedRecord {
    let head: &ChainHead = harness.session.head().unwrap();
    let link: ChainLink = head.next_link().unwrap();
    let meta = RecordMeta {
        event_id: EventId::from_bytes([0xaa; 16]),
        occurred_at: Timestamp::UNIX_EPOCH,
        actor: event_records::Actor::Master,
    };
    let kind = EventKind::from_code(0xF001);
    let record = EventRecord::new_test_kind(link, meta, kind, flags, vec![1, 2, 3]).unwrap();
    EncodedRecord::encode(record).unwrap()
}

#[test]
fn an_unknown_non_critical_kind_is_skipped_by_projection() {
    let harness = Harness::new();
    let state = harness.session.state();
    let unknown = test_record(&harness, EventFlags::NONE);
    let delta = project(state, unknown.record()).unwrap();
    assert!(delta.changes().is_empty());
    assert_eq!(delta.head(), Some(unknown.record().seq()));

    let mut next = state.clone();
    next.apply(&delta);
    assert_eq!(next.head_seq(), Some(unknown.record().seq()));
    let mut expected = state.clone();
    expected.apply(&delta);
    assert_eq!(next, expected);

    let mut log = harness.log.clone();
    log.push(unknown);
    let (rebuilt, head) = rebuild(key(), log.iter()).unwrap();
    assert_eq!(rebuilt.head_seq(), head.map(|head| head.seq()));
    assert_eq!(rebuilt.tree(), state.tree());
    assert_eq!(rebuilt.policy(), state.policy());
}

#[test]
fn an_unknown_critical_kind_stops_projection() {
    let harness = Harness::new();
    let unknown = test_record(&harness, EventFlags::CRITICAL);
    let error = project(harness.session.state(), unknown.record()).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::UnknownCriticalKind { kind: 0xF001 }
    );
}

#[test]
fn a_chain_cut_before_a_required_follow_up_does_not_rebuild() {
    let mut harness = Harness::new();
    let item = harness.enqueue(turn_payload());
    harness.claim(item);
    let cut = &harness.log[..harness.log.len() - 1];
    let error = rebuild(key(), cut.iter()).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Validation {
            rule: hn_code_session::ValidationRule::MisplacedUserMessage
        }
    );
}

#[test]
fn rebuild_of_an_empty_log_is_empty() {
    let (state, head) = rebuild(key(), std::iter::empty()).unwrap();
    assert!(head.is_none());
    assert_eq!(state.head_seq(), None);
}

#[test]
fn deltas_merge_in_order_and_keep_the_last_head() {
    let mut harness = Harness::new();
    let (_, turn) = harness.finished_turn();
    let item = harness.enqueue(ItemPayload::Turn(TurnPayload::SetActiveBranch {
        leaf: turn,
    }));
    let at = harness.now();
    let plan = harness
        .session
        .apply_set_active_branch(item, at, &mut harness.ids)
        .unwrap();
    let commit = plan.commit();
    assert!(matches!(
        commit.projection().changes(),
        [ProjectionChange::ActiveLeafChanged { .. }]
    ));
    assert_eq!(
        commit.projection().head(),
        Some(commit.events().last().unwrap().record.record().seq())
    );
}

#[test]
fn blobs_named_by_events_are_registered_and_held_by_their_event() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let blob = event_records::BlobRef {
        digest: integrity_base::BlobDigest::of(b"args"),
        size: 4,
        media_type: event_records::MediaType::new("application/json").unwrap(),
    };
    harness.ensure_parent(turn, round);
    let mut request =
        harness.child_request(turn, round, 1, read_effects(), ToolDecision::AutoAllowed);
    request.args_digest = blob.digest;
    request.args_size = blob.size;
    request.args = ArgsContent::Blob {
        blob: blob.clone(),
        preview: BoundedText::new("{").unwrap(),
    };
    let plan = harness
        .build(|builder, ids| {
            let id = hn_code_session::IdSource::event_id(ids)?;
            builder.event(id, hn_code_session::re_exports::Actor::Master, request)?;
            Ok(())
        })
        .unwrap();
    let commit = harness.commit(plan);
    assert_eq!(commit.blobs().len(), 1);
    assert_eq!(commit.blobs()[0].digest, blob.digest);
    assert_eq!(
        commit.blob_holds(),
        [hn_code_session::BlobHold {
            digest: blob.digest,
            holder: hn_code_session::BlobHolder::Event(commit.events()[0].record.record().seq()),
        }]
    );
}

#[test]
fn a_replay_blob_is_registered_and_held_by_its_model_call() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let blob = event_records::BlobRef {
        digest: integrity_base::BlobDigest::of(b"[]"),
        size: 2,
        media_type: event_records::MediaType::new(event_records::REPLAY_MEDIA_TYPE).unwrap(),
    };
    let completed = hn_code_session::ModelCallCompleted {
        turn_id: turn,
        round,
        status: event_records::ModelCallStatus::Ok,
        finish_reason: None,
        intent_count: 0,
        error_class: None,
        usage: event_records::Usage::default(),
        latency_ms: 0,
        first_event_ms: None,
        served_model: None,
        served_provider: None,
        replay: Some(event_records::ReplayContent {
            format: BoundedText::new("openrouter.reasoning_details.v1").unwrap(),
            body: event_records::ReplayBody::Blob(blob.clone()),
        }),
    };
    let plan = harness
        .build(|builder, ids| {
            let id = hn_code_session::IdSource::event_id(ids)?;
            builder.event(
                id,
                hn_code_session::re_exports::Actor::Master,
                completed.clone(),
            )?;
            Ok(())
        })
        .unwrap();
    let commit = harness.commit(plan);
    assert_eq!(commit.blobs().len(), 1);
    assert_eq!(commit.blobs()[0].digest, blob.digest);
    assert_eq!(
        commit.blob_holds(),
        [hn_code_session::BlobHold {
            digest: blob.digest,
            holder: hn_code_session::BlobHolder::Event(commit.events()[0].record.record().seq()),
        }]
    );
    let call = &harness.rows.model_calls[&(turn, round)];
    assert_eq!(call.replay, completed.replay);
}

#[test]
fn item_payload_blobs_are_held_and_released_on_replace() {
    let mut harness = Harness::new();
    let digest = integrity_base::BlobDigest::of(b"attachment");
    let attachment = work_queue::Attachment {
        digest,
        name: work_queue::AttachmentName::new("a.txt").unwrap(),
        size: 10,
        media_type: work_queue::UploadMediaType::new("text/plain").unwrap(),
    };
    let message =
        TurnMessage::new(MessageContent::inline("hi").unwrap(), vec![attachment]).unwrap();
    let payload = ItemPayload::Turn(TurnPayload::Turn(message));
    let item = harness.enqueue(payload);
    assert_eq!(harness.rows.turns.len(), 0);
    let by = harness.by();
    let expected = harness.session.queue().item(item).unwrap().revision();
    let replace = work_queue::EditCommand::Replace {
        item,
        expected,
        payload: turn_payload(),
    };
    let mutations = harness.session.queue().edit(&replace, by).unwrap();
    let plan = harness
        .build(|builder, _| {
            builder.queue_all(mutations);
            Ok(())
        })
        .unwrap();
    let commit = harness.commit(plan);
    assert_eq!(
        commit.blob_releases(),
        [hn_code_session::BlobHold {
            digest,
            holder: hn_code_session::BlobHolder::Item(item),
        }]
    );
    assert!(commit.blob_holds().is_empty());
}

#[test]
fn restore_rejects_rows_that_contradict_each_other() {
    let mut harness = Harness::new();
    harness.start_turn();
    let mut snapshot = harness.rows.snapshot(&harness.session);
    snapshot.running = None;
    assert!(matches!(
        SessionState::restore(&snapshot).unwrap_err().kind(),
        ErrorKind::Corrupt { .. }
    ));
    let mut snapshot = harness.rows.snapshot(&harness.session);
    snapshot.turns[0].parent_turn_id = Some(TurnId::from_bytes([99; 16]));
    assert!(matches!(
        SessionState::restore(&snapshot).unwrap_err().kind(),
        ErrorKind::Corrupt { .. }
    ));
    let mut snapshot = harness.rows.snapshot(&harness.session);
    snapshot.turns[0].depth = 5;
    assert!(matches!(
        SessionState::restore(&snapshot).unwrap_err().kind(),
        ErrorKind::Corrupt { .. }
    ));
    let mut snapshot = harness.rows.snapshot(&harness.session);
    snapshot.summary.active_leaf = Some(TurnId::from_bytes([99; 16]));
    assert!(SessionState::restore(&snapshot).is_err());
}

#[test]
fn restore_rejects_duplicate_turn_item_ownership() {
    let mut harness = Harness::new();
    harness.start_turn();
    let mut snapshot = harness.rows.snapshot(&harness.session);
    let mut duplicate = snapshot.turns[0].clone();
    duplicate.turn_id = TurnId::from_bytes([98; 16]);
    snapshot.turns.push(duplicate);

    let error = SessionState::restore(&snapshot).unwrap_err();
    assert!(matches!(
        error.kind(),
        ErrorKind::Corrupt { detail: "item", .. }
    ));
}

#[test]
fn restore_rejects_cyclic_turn_tree() {
    let mut harness = Harness::new();
    harness.start_turn();
    let mut snapshot = harness.rows.snapshot(&harness.session);
    let root_id = snapshot.turns[0].turn_id;
    let child_id = TurnId::from_bytes([98; 16]);
    let mut child = snapshot.turns[0].clone();
    child.turn_id = child_id;
    child.item_id = ItemId::from_bytes([97; 16]);
    child.parent_turn_id = Some(root_id);
    child.depth = 1;
    snapshot.turns[0].parent_turn_id = Some(child_id);
    snapshot.turns[0].depth = 1;
    snapshot.turns.push(child);

    let error = SessionState::restore(&snapshot).unwrap_err();
    assert!(matches!(
        error.kind(),
        ErrorKind::Corrupt {
            detail: "cycle",
            ..
        }
    ));
}

#[test]
fn restore_rejects_saturated_turn_depth() {
    let mut harness = Harness::new();
    harness.start_turn();
    let mut snapshot = harness.rows.snapshot(&harness.session);
    snapshot.turns[0].depth = u32::MAX;

    let error = SessionState::restore(&snapshot).unwrap_err();
    assert!(matches!(
        error.kind(),
        ErrorKind::Corrupt {
            detail: "depth",
            ..
        }
    ));
}

#[test]
fn a_restored_session_keeps_planning() {
    let mut harness = Harness::new();
    let (item, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    harness.close_round(turn, round, FinishReason::EndTurn);
    let snapshot = harness.rows.snapshot(&harness.session);
    let restored =
        hn_code_session::Session::restore(snapshot, work_queue::QueueLimits::default()).unwrap();
    harness.session = restored;
    let commit = harness.complete(item, CompletionPath::Completed);
    assert_eq!(
        commit.summary().status,
        hn_code_session::SessionStatus::Idle
    );
    assert_consistent(&harness);
}
