//! Approval cards from events, responding, and the first-writer-wins race.

use event_records::{
    Actor as RecordActor, ApprovalOutcome as RecordOutcome, PolicyDecision as RecordDecision,
    ToolStatus as RecordStatus,
};
use hn_code_client_state::TransportEvent;
use hn_code_client_state::view::{
    Actor, AllowRule, ApprovalCardState, ApprovalDecision, ApprovalFilter, ApprovalOutcome,
    ApprovalState, ClientEvent, FileChange, Intent, IntentFailure, IntentReply, IntentStatus,
    Mutation, ProjectionState, ReadRequest, Replayed, RuleMatcher, SessionChange, ToolCallState,
    ToolEffect, ToolStatus,
};
use protocol::{
    ApprovalFilter as WireFilter, ApprovalList, ApprovalResponded, ApprovalState as WireState,
    ApprovalSummaryW, ClientBody, Corr, ErrorDetail, PreconditionCurrent, RespondApproval,
    ServerBody, UnixMillis, WireActor, WireError,
};

use crate::common::{
    Harness, SESSION, TURN, events, master, qsession, sends, session_changes, statuses,
};
use crate::tool_events::{
    APPROVAL, CALL, DEVICE_A, DEVICE_B, approval_requested, approval_resolved, completed, feed,
    requested, running_turn, started,
};

/// A running turn whose call waits for approval.
fn pending() -> (Harness, protocol::SubId, crate::common::Chain) {
    let (mut harness, sub, mut chain) = running_turn();
    let events = vec![
        chain.event(requested(CALL, RecordDecision::NeedsApproval)),
        chain.event(approval_requested(APPROVAL, CALL)),
    ];
    feed(&mut harness, sub, events);
    (harness, sub, chain)
}

#[test]
fn a_pending_card_carries_the_proposed_diff() {
    let (harness, _, _) = pending();
    let view = harness.session_view();
    let (_, call) = view.tool_call(CALL).unwrap();
    let diff = call.approval.as_ref().unwrap().proposed_diff.as_ref();
    let diff = diff.expect("proposed diff");
    assert_eq!(
        (diff.files_total, diff.insertions, diff.deletions),
        (1, 2, 1)
    );
    assert_eq!(diff.files[0].path, "src/lib.rs");
}

fn card_state(harness: &Harness) -> ApprovalCardState {
    let view = harness.session_view();
    let (_, call) = view.tool_call(CALL).unwrap();
    call.approval.as_ref().unwrap().state.clone()
}

fn respond(decision: ApprovalDecision, remember: Option<AllowRule>) -> Intent {
    Intent::Mutate(Mutation::RespondApproval {
        session: qsession(),
        approval: APPROVAL,
        decision,
        remember,
    })
}

fn respond_sent(effects: &[hn_code_client_state::Effect]) -> (Corr, RespondApproval) {
    sends(effects)
        .into_iter()
        .find_map(|frame| match &frame.body {
            ClientBody::RespondApproval(body) => Some((frame.parts.corr, body.clone())),
            _ => None,
        })
        .expect("a RespondApproval was sent")
}

fn already_resolved(state: WireState, by: WireActor) -> ServerBody {
    let current = PreconditionCurrent::ApprovalResolved {
        outcome: state,
        by: Some(by),
    }
    .to_open()
    .unwrap();
    ServerBody::WireError(
        WireError::new(
            &ErrorDetail::PreconditionFailed { current },
            "approval already resolved",
            None,
        )
        .unwrap(),
    )
}

#[test]
fn approval_card_is_pending_until_resolved_and_names_the_responder() {
    let (mut harness, sub, mut chain) = pending();
    let view = harness.session_view();
    let work = hn_code_client_state::view::WorkStatus::of(&view).unwrap();
    assert_eq!(work.waiting_on, Some(APPROVAL));
    let pending: Vec<_> = view.pending_approvals().collect();
    assert_eq!(pending.len(), 1);
    let (_, call, card) = pending[0];
    assert_eq!(call.id, CALL);
    assert_eq!(card.tool, "run_command");
    assert_eq!(card.args_preview, "cargo test");
    assert_eq!(card.effects, [ToolEffect::RunProcess]);

    let resolved = chain.event_by(
        approval_resolved(APPROVAL, CALL, RecordOutcome::Approved),
        RecordActor::Device(DEVICE_B),
    );
    let effects = feed(
        &mut harness,
        sub,
        vec![resolved, chain.event(started(CALL))],
    );
    assert!(
        session_changes(&effects).contains(&&SessionChange::ApprovalResolved {
            turn: TURN,
            call: CALL,
            approval: APPROVAL,
            outcome: ApprovalOutcome::Approved,
        })
    );
    let ApprovalCardState::Resolved(resolution) = card_state(&harness) else {
        panic!("resolved card");
    };
    assert_eq!(resolution.outcome, ApprovalOutcome::Approved);
    assert_eq!(resolution.by, Actor::Device(DEVICE_B));
    assert_eq!(harness.session_view().pending_approvals().count(), 0);
}

#[test]
fn respond_approval_sends_one_keyed_request_with_its_rule_and_completes_typed() {
    let (mut harness, _, _) = pending();
    let rule = AllowRule {
        tool: String::from("run_command"),
        effect: ToolEffect::RunProcess,
        matcher: RuleMatcher::ArgvPrefix(vec![String::from("cargo"), String::from("test")]),
        environment: None,
    };
    let (id, effects) = harness.intent(respond(ApprovalDecision::Approve, Some(rule)));
    assert_eq!(statuses(&effects, id), [&IntentStatus::Queued]);
    let (corr, body) = respond_sent(&effects);
    assert_eq!(body.session_id, SESSION);
    assert_eq!(body.approval_id, APPROVAL);
    assert_eq!(body.decision, protocol::Decision::Approve);
    let remember = body.remember.unwrap();
    assert_eq!(remember.tool, "run_command");
    assert_eq!(remember.effect, protocol::ToolEffect::new(3));
    assert_eq!(
        protocol::RuleMatcher::from_open(&remember.matcher).unwrap(),
        Some(protocol::RuleMatcher::ArgvPrefix(vec![
            String::from("cargo"),
            String::from("test")
        ]))
    );
    let effects = harness.reply(
        corr,
        ServerBody::ApprovalResponded(ApprovalResponded {
            approval_id: APPROVAL,
            outcome: protocol::ApprovalOutcome::APPROVED,
            by: WireActor::Device(DEVICE_A),
            resolved_seq: 6,
            replayed: protocol::Replayed::No,
        }),
    );
    let [IntentStatus::Completed(IntentReply::ApprovalResponded(reply, Replayed::No))] =
        statuses(&effects, id).as_slice()
    else {
        panic!("typed reply");
    };
    assert_eq!(reply.approval, APPROVAL);
    assert_eq!(reply.outcome, ApprovalOutcome::Approved);
    assert_eq!(reply.by, Actor::Device(DEVICE_A));
    assert_eq!(reply.resolved_seq, 6);
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn deny_carries_its_reason() {
    let (mut harness, _, _) = pending();
    let (_, effects) = harness.intent(respond(
        ApprovalDecision::Deny {
            reason: String::from("not on main"),
        },
        None,
    ));
    let (_, body) = respond_sent(&effects);
    assert_eq!(
        body.decision,
        protocol::Decision::Deny {
            reason: String::from("not on main")
        }
    );
    assert_eq!(body.remember, None);
}

#[test]
fn losing_client_sees_approval_resolved_by_the_winner_as_a_typed_failure() {
    let (mut harness, sub, mut chain) = pending();
    let (id, effects) = harness.intent(respond(ApprovalDecision::Approve, None));
    let (corr, _) = respond_sent(&effects);
    // Client B answered first; its resolution reaches A through the session.
    let resolved = chain.event_by(
        approval_resolved(APPROVAL, CALL, RecordOutcome::Denied),
        RecordActor::Device(DEVICE_B),
    );
    feed(&mut harness, sub, vec![resolved]);
    let effects = harness.reply(
        corr,
        already_resolved(WireState::DENIED, WireActor::Device(DEVICE_B)),
    );
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::ApprovalResolved {
            state: ApprovalState::Denied,
            by: Some(Actor::Device(DEVICE_B)),
        })]
    );
    let ApprovalCardState::Resolved(resolution) = card_state(&harness) else {
        panic!("resolved card");
    };
    assert_eq!(resolution.outcome, ApprovalOutcome::Denied);
    assert_eq!(resolution.by, Actor::Device(DEVICE_B));
    // The race is lost, not a conflict to rebase: nothing stays queued.
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn late_respond_after_a_stop_fails_with_precondition_failed_approval_resolved() {
    let (mut harness, _, _) = pending();
    let (id, effects) = harness.intent(respond(ApprovalDecision::Approve, None));
    let (corr, _) = respond_sent(&effects);
    let effects = harness.reply(
        corr,
        already_resolved(WireState::CANCELLED_BY_STOP, WireActor::Device(DEVICE_B)),
    );
    let [IntentStatus::Failed(IntentFailure::ApprovalResolved { state, by })] =
        statuses(&effects, id).as_slice()
    else {
        panic!("typed failure");
    };
    assert_eq!(*state, ApprovalState::CancelledByStop);
    assert_eq!(state.outcome(), Some(ApprovalOutcome::CancelledByStop));
    assert_eq!(*by, Some(Actor::Device(DEVICE_B)));
}

#[test]
fn stop_while_pending_resolves_the_card_as_cancelled_by_the_stopper() {
    let (mut harness, sub, mut chain) = pending();
    let resolved = chain.event_by(
        approval_resolved(APPROVAL, CALL, RecordOutcome::CancelledByStop),
        RecordActor::Device(DEVICE_A),
    );
    let effects = feed(
        &mut harness,
        sub,
        vec![
            resolved,
            chain.event(completed(CALL, RecordStatus::Cancelled)),
        ],
    );
    assert!(session_changes(&effects).iter().any(|change| matches!(
        change,
        SessionChange::ApprovalResolved {
            outcome: ApprovalOutcome::CancelledByStop,
            ..
        }
    )));
    let ApprovalCardState::Resolved(resolution) = card_state(&harness) else {
        panic!("resolved card");
    };
    assert_eq!(resolution.outcome, ApprovalOutcome::CancelledByStop);
    assert_eq!(resolution.by, Actor::Device(DEVICE_A));
    let view = harness.session_view();
    let (_, call) = view.tool_call(CALL).unwrap();
    let ToolCallState::Completed(result) = &call.state else {
        panic!("completed call");
    };
    assert_eq!(result.status, ToolStatus::Cancelled);
}

#[test]
fn restart_resolves_the_card_as_interrupted_by_the_master() {
    let (mut harness, sub, mut chain) = pending();
    let events = vec![
        chain.event(approval_resolved(
            APPROVAL,
            CALL,
            RecordOutcome::Interrupted,
        )),
        chain.event(completed(CALL, RecordStatus::Interrupted)),
    ];
    feed(&mut harness, sub, events);
    let ApprovalCardState::Resolved(resolution) = card_state(&harness) else {
        panic!("resolved card");
    };
    assert_eq!(resolution.outcome, ApprovalOutcome::Interrupted);
    assert_eq!(resolution.by, Actor::Master);
}

#[test]
fn a_second_resolution_of_one_approval_is_an_integrity_failure() {
    let (mut harness, sub, mut chain) = pending();
    let twice = vec![
        chain.event(approval_resolved(APPROVAL, CALL, RecordOutcome::Approved)),
        chain.event(approval_resolved(APPROVAL, CALL, RecordOutcome::Denied)),
    ];
    let effects = feed(&mut harness, sub, twice);
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::IntegrityFailed { .. }))
    );
    assert!(matches!(
        harness.session_view().projection,
        ProjectionState::IntegrityFailed(_)
    ));
}

#[test]
fn starting_a_call_whose_approval_is_still_pending_is_an_integrity_failure() {
    let (mut harness, sub, mut chain) = pending();
    let effects = feed(&mut harness, sub, vec![chain.event(started(CALL))]);
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::IntegrityFailed { .. }))
    );
}

#[test]
fn response_lost_to_a_reconnect_is_resent_with_the_same_key() {
    let (mut harness, _, _) = pending();
    let (id, effects) = harness.intent(respond(ApprovalDecision::Approve, None));
    let (_, first) = respond_sent(&effects);
    let lost = harness.transport(TransportEvent::Closed);
    assert_eq!(statuses(&lost, id), [&IntentStatus::Uncertain]);
    harness.advance(std::time::Duration::from_secs(60));
    let effects = harness.connect_ready();
    let (_, second) = respond_sent(&effects);
    assert_eq!(first.idempotency_key, second.idempotency_key);
}

#[test]
fn malformed_remember_rule_is_refused_locally_and_nothing_is_sent() {
    let (mut harness, _, _) = pending();
    let rule = AllowRule {
        tool: String::from("run_command"),
        effect: ToolEffect::RunProcess,
        matcher: RuleMatcher::ArgvPrefix(Vec::new()),
        environment: None,
    };
    let (id, effects) = harness.intent(respond(ApprovalDecision::Approve, Some(rule)));
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Failed(IntentFailure::InvalidRequest { .. })]
    ));
    assert!(
        !sends(&effects)
            .iter()
            .any(|frame| matches!(frame.body, ClientBody::RespondApproval(_)))
    );
}

#[test]
fn list_approvals_reads_typed_summaries() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::ListApprovals {
        master: master(),
        session: Some(SESSION),
        filter: ApprovalFilter::Recent,
        before: Some(40),
        limit: 10,
    }));
    let frame = sends(&effects)
        .into_iter()
        .find(|frame| matches!(frame.body, ClientBody::ListApprovals(_)))
        .expect("listed");
    let ClientBody::ListApprovals(list) = &frame.body else {
        panic!("matched above");
    };
    assert_eq!(list.state, WireFilter::Recent);
    assert_eq!(list.session_id, Some(SESSION));
    assert_eq!(list.before, Some(40));
    let corr = frame.parts.corr;
    let effects = harness.reply(
        corr,
        ServerBody::ApprovalList(ApprovalList {
            approvals: vec![ApprovalSummaryW {
                session_id: SESSION,
                approval_id: APPROVAL,
                turn_id: TURN,
                tool_call_id: CALL,
                tool: String::from("run_command"),
                effects: vec![protocol::ToolEffect::new(3)],
                args_preview: String::from("cargo test"),
                args: None,
                args_digest: protocol::WireDigest::from_bytes([0; 32]),
                args_size: 0,
                environment: None,
                remember_scopes: Vec::new(),
                requested_seq: 39,
                requested_at_ms: UnixMillis(5),
                state: WireState::TIMED_OUT,
                by: Some(WireActor::Master),
                proposed_diff: Some(protocol::DiffSummaryW {
                    blob: protocol::BlobRefW {
                        digest: protocol::WireDigest::from_bytes([8; 32]),
                        size: 20,
                        media_type: String::from("text/x-diff"),
                    },
                    files: vec![protocol::DiffFileW {
                        path: String::from("src/a.rs"),
                        change: protocol::FileChangeW::ADDED,
                        insertions: 3,
                        deletions: 0,
                    }],
                    files_total: 1,
                    insertions: 3,
                    deletions: 0,
                }),
            }],
            next: Some(39),
        }),
    );
    let [IntentStatus::Completed(IntentReply::Approvals { approvals, next })] =
        statuses(&effects, id).as_slice()
    else {
        panic!("approval listing");
    };
    assert_eq!(*next, Some(39), "the next page starts below the last row");
    assert_eq!(approvals[0].requested_seq, 39);
    assert_eq!(approvals[0].session, qsession());
    assert_eq!(approvals[0].state, ApprovalState::TimedOut);
    assert_eq!(approvals[0].effects, [ToolEffect::RunProcess]);
    assert_eq!(approvals[0].by, Some(Actor::Master));
    let diff = approvals[0].proposed_diff.as_ref().expect("proposed diff");
    assert_eq!(
        (diff.files_total, diff.insertions, diff.deletions),
        (1, 3, 0)
    );
    assert_eq!((diff.blob.size, diff.files.len()), (20, 1));
    assert_eq!(diff.files[0].path, "src/a.rs");
    assert_eq!(diff.files[0].change, FileChange::Added);
}

#[test]
fn exact_approval_arguments_are_bound_to_identity_and_full_digest() {
    use hn_code_client_state::view::{BlobTextStep, ToolArgsOf, ToolArgsText, ToolArgsView};
    let text = b"{}";
    let digest = event_records::re_exports::BlobDigest::of(text);
    let mut reader =
        ToolArgsText::new(qsession(), ToolArgsOf::Approval(APPROVAL), digest, 2, 1).unwrap();
    assert!(matches!(
        reader.start().unwrap(),
        BlobTextStep::Read(ReadRequest::ReadToolArgs {
            of: ToolArgsOf::Approval(APPROVAL),
            offset: 0,
            len: 1,
            ..
        })
    ));
    let wrong = ToolArgsView {
        of: ToolArgsOf::Approval(id_base::ApprovalId::from_bytes([99; 16])),
        digest,
        offset: 0,
        total_size: 2,
        data: vec![b'{'],
    };
    let _refused = reader.push(wrong).unwrap_err();
    let first = ToolArgsView {
        of: ToolArgsOf::Approval(APPROVAL),
        digest,
        offset: 0,
        total_size: 2,
        data: vec![b'{'],
    };
    assert!(matches!(
        reader.push(first).unwrap(),
        BlobTextStep::Read(ReadRequest::ReadToolArgs {
            offset: 1,
            len: 1,
            ..
        })
    ));
    let last = ToolArgsView {
        of: ToolArgsOf::Approval(APPROVAL),
        digest,
        offset: 1,
        total_size: 2,
        data: vec![b']'],
    };
    let _forged = reader.push(last).unwrap_err();
}

#[test]
fn children_page_at_verified_head_requires_matching_hash() {
    let (mut harness, _, _) = running_turn();
    let head = harness.session_view().head_seq;
    let (id, effects) = harness.intent(Intent::Read(ReadRequest::ReadChildren {
        session: qsession(),
        parent: CALL,
        cursor: None,
        byte_limit: 4096,
    }));
    let frame = sends(&effects)
        .into_iter()
        .find(|frame| matches!(frame.body, ClientBody::ReadChildren(_)))
        .unwrap();
    let effects = harness.reply(
        frame.parts.corr,
        ServerBody::ChildrenPage(protocol::ChildrenPage {
            head_seq: head,
            head_hash: protocol::WireEventHash::from_bytes([0; 32]),
            total: 0,
            rows: vec![],
            next: None,
        }),
    );
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::MalformedResponse)]
    );
    assert_eq!(harness.session_view().head_seq, head);
}
