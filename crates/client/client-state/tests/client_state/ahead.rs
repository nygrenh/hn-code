//! What waits beyond the verified head, shown while replay catches up (S3-2 §5.5).

use event_records::{
    ApprovalOutcome as RecordOutcome, PolicyDecision as RecordDecision, ToolStatus as RecordStatus,
    re_exports::BlobDigest,
};
use hn_code_client_state::view::{
    ApprovalDecision, ClientEvent, Intent, Mutation, ProjectionState, SyncState,
};
use hn_code_client_state::{Effect, TransportEvent};
use id_base::{ApprovalId, ToolCallId};
use protocol::{
    ApprovalFilter, ApprovalList, ApprovalResponded, ApprovalState, ApprovalSummaryW, ClientBody,
    Corr, GapTarget, Live, OpenScriptPage, OpenScriptW, ResetReason, ScriptCallW, ServerBody,
    SessionFlags, SessionStatus, SessionStatusPush, SubHead, SubId, Subscribed, SubscriptionReset,
    ToolOriginW, ToolSubjectW, UnixMillis, WireActor, WireDigest, WireEvent, WireEventHash,
};

use crate::common::{
    Chain, Harness, SESSION, TURN, events, master, qsession, sends, turn_started, user_message,
};
use crate::tool_events::{
    APPROVAL, CALL, DEVICE_B, approval_requested, approval_resolved, completed, feed, requested,
    started,
};

const OLD_CALL: ToolCallId = ToolCallId::from_bytes([60; 16]);
const OLD_APPROVAL: ApprovalId = ApprovalId::from_bytes([61; 16]);
const SCRIPT: ToolCallId = ToolCallId::from_bytes([62; 16]);

/// A log with an answered approval at 5 and a waiting one at `waiting_seq`.
struct Log {
    events: Vec<WireEvent>,
    chain: Chain,
    waiting_seq: u64,
}

impl Log {
    fn new() -> Self {
        let mut chain = Chain::new(SESSION);
        let mut events = vec![chain.genesis(master())];
        for body in [
            turn_started(TURN, None, None),
            user_message(TURN, "go"),
            requested(OLD_CALL, RecordDecision::NeedsApproval),
            approval_requested(OLD_APPROVAL, OLD_CALL),
            approval_resolved(OLD_APPROVAL, OLD_CALL, RecordOutcome::Approved),
            started(OLD_CALL),
            completed(OLD_CALL, RecordStatus::Ok),
            requested(CALL, RecordDecision::NeedsApproval),
            approval_requested(APPROVAL, CALL),
        ] {
            events.push(chain.event(body));
        }
        let waiting_seq = events.last().unwrap().seq;
        Self {
            events,
            chain,
            waiting_seq,
        }
    }

    /// Removes the first `count` events.
    fn take(&mut self, count: usize) -> Vec<WireEvent> {
        self.events.drain(..count).collect()
    }
}

fn subscribed(harness: &mut Harness, effects: &[Effect], head_seq: u64) -> (SubId, Vec<Effect>) {
    subscribed_as(harness, effects, head_seq, SessionStatus::AWAITING_APPROVAL)
}

fn subscribed_as(
    harness: &mut Harness,
    effects: &[Effect],
    head_seq: u64,
    status: SessionStatus,
) -> (SubId, Vec<Effect>) {
    let frame = sends(effects)
        .into_iter()
        .find(|frame| matches!(frame.body, ClientBody::SubscribeSession(_)))
        .expect("a session subscribe was sent");
    let (corr, sub) = (frame.parts.corr, frame.parts.sub);
    let effects = harness.reply(
        corr,
        ServerBody::Subscribed(Subscribed {
            head: SubHead::Session {
                head_seq,
                head_hash: None,
                status,
            },
        }),
    );
    (sub, effects)
}

/// Opens the session far behind `head_seq` while an approval waits.
fn join(head_seq: u64) -> (Harness, SubId, Corr) {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(Intent::OpenSession {
        session: qsession(),
        deltas: hn_code_client_state::view::DeltaPreference::On,
        follow: hn_code_client_state::view::FollowMode::Live,
    });
    let (sub, effects) = subscribed(&mut harness, &effects, head_seq);
    let corr = listing(&effects).expect("the waiting approvals are read");
    (harness, sub, corr)
}

/// Opens the session far behind `head_seq` while a script runs and nothing waits.
fn join_running(head_seq: u64) -> (Harness, SubId, Corr) {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(Intent::OpenSession {
        session: qsession(),
        deltas: hn_code_client_state::view::DeltaPreference::On,
        follow: hn_code_client_state::view::FollowMode::Live,
    });
    let (sub, effects) = subscribed_as(&mut harness, &effects, head_seq, SessionStatus::RUNNING);
    assert_eq!(listing(&effects), None, "nothing is said to wait");
    let corr = open_read(&effects).expect("the running script is read");
    (harness, sub, corr)
}

/// The overlay's approval listing among `effects`.
fn listing(effects: &[Effect]) -> Option<Corr> {
    sends(effects)
        .into_iter()
        .find_map(|frame| match &frame.body {
            ClientBody::ListApprovals(body) => {
                assert_eq!(body.session_id, Some(SESSION));
                assert_eq!(body.state, ApprovalFilter::Pending);
                Some(frame.parts.corr)
            }
            _ => None,
        })
}

/// The overlay's read of the running script among `effects`.
fn open_read(effects: &[Effect]) -> Option<Corr> {
    sends(effects)
        .into_iter()
        .find_map(|frame| match &frame.body {
            ClientBody::ReadOpenScript(body) => {
                assert_eq!(body.session_id, SESSION);
                Some(frame.parts.corr)
            }
            _ => None,
        })
}

/// The script at `script_seq` with `children` listed of `total` open ones.
fn open_page(
    head_seq: u64,
    script_seq: u64,
    total: u32,
    children: &[(ToolCallId, u64)],
) -> ServerBody {
    let rows = children.iter().zip(0..).map(|((call, seq), ordinal)| {
        let mut row = script_row(*call, *seq);
        row.origin = ToolOriginW::Script {
            parent: SCRIPT,
            ordinal,
            line_hint: None,
        };
        row.tool = "read_file".into();
        row
    });
    ServerBody::OpenScriptPage(OpenScriptPage {
        open: Some(Box::new(OpenScriptW {
            head_seq,
            head_hash: WireEventHash::from_bytes([1; 32]),
            script: script_row(SCRIPT, script_seq),
            total,
            rows: rows.collect(),
        })),
    })
}

fn waiting(approval: ApprovalId, call: ToolCallId, requested_seq: u64) -> ApprovalSummaryW {
    ApprovalSummaryW {
        session_id: SESSION,
        approval_id: approval,
        turn_id: TURN,
        tool_call_id: call,
        tool: "run_command".into(),
        effects: Vec::new(),
        args_preview: "cargo test".into(),
        args: None,
        args_digest: WireDigest::from_bytes([0; 32]),
        args_size: 10,
        environment: None,
        remember_scopes: Vec::new(),
        requested_seq,
        requested_at_ms: UnixMillis(1),
        state: ApprovalState::PENDING,
        by: None,
        proposed_diff: None,
    }
}

fn list(approvals: Vec<ApprovalSummaryW>) -> ServerBody {
    ServerBody::ApprovalList(ApprovalList {
        approvals,
        next: None,
    })
}

fn status(pending: u32, oldest: Option<ApprovalId>, head_seq: u64) -> ServerBody {
    ServerBody::SessionStatusPush(SessionStatusPush {
        status: if pending > 0 {
            SessionStatus::AWAITING_APPROVAL
        } else {
            SessionStatus::RUNNING
        },
        pending_approvals: pending,
        oldest_approval: oldest,
        waiting_plan: None,
        open_choice: None,
        flags: SessionFlags {
            archived: protocol::Archived::No,
            unavailable: protocol::Availability::Ok,
        },
        head_seq,
    })
}

fn script_row(call: ToolCallId, requested_seq: u64) -> ScriptCallW {
    let code = r#"{"code":"await tools.run_command(argv=['cargo','test'])"}"#;
    ScriptCallW {
        call_id: call,
        turn_id: TURN,
        round: 1,
        origin: ToolOriginW::Model {
            provider_call_id: "call".into(),
            ordinal: 0,
        },
        tool: "run_script".into(),
        subject: ToolSubjectW::Delegated {
            short_description: String::new(),
        },
        args_digest: WireDigest::from_bytes(BlobDigest::of(code.as_bytes()).into_bytes()),
        args_size: code.len() as u64,
        args_preview: code.into(),
        args: None,
        started: true,
        status: None,
        exit_code: None,
        duration_ms: None,
        partial_effects: protocol::Effects::NONE,
        capture: None,
        output: None,
        diff: None,
        summary: None,
        child_digest: None,
        requested_seq,
    }
}

/// The ids shown as waiting: verified ones first, then those ahead.
fn shown(harness: &Harness) -> (Vec<ApprovalId>, Vec<ApprovalId>) {
    let view = harness.session_view();
    (
        view.pending_approvals()
            .map(|(_, _, card)| card.id)
            .collect(),
        view.ahead.as_ref().map_or_else(Vec::new, |ahead| {
            ahead.approvals.iter().map(|row| row.id).collect()
        }),
    )
}

#[test]
fn a_far_behind_join_shows_the_waiting_approval_until_replay_reaches_it() {
    let mut log = Log::new();
    let seq = log.waiting_seq;
    let (mut harness, sub, corr) = join(seq);
    harness.reply(corr, list(vec![waiting(APPROVAL, CALL, seq)]));
    assert_eq!(shown(&harness), (vec![], vec![APPROVAL]));
    let view = harness.session_view();
    // Nothing was verified by a read.
    assert_eq!((view.head_seq, view.turns.len()), (0, 0));
    assert_eq!(view.ahead.as_ref().unwrap().tag, seq);

    // The old, answered approval never appears as waiting.
    for _ in 1..seq {
        let events = log.take(1);
        feed(&mut harness, sub, events);
        assert_eq!(shown(&harness), (vec![], vec![APPROVAL]));
    }
    let events = log.take(1);
    feed(&mut harness, sub, events);
    assert_eq!(shown(&harness), (vec![APPROVAL], vec![]));
    let view = harness.session_view();
    assert_eq!(view.ahead, None);
    assert_eq!(view.projection, ProjectionState::Current);
}

#[test]
fn the_running_script_and_its_open_calls_show_until_replay_reaches_them() {
    let mut log = Log::new();
    // The log requests `CALL` at 9; the script stands at 8, and two calls are not listed.
    let (mut harness, sub, corr) = join_running(100);
    harness.reply(corr, open_page(101, 8, 3, &[(CALL, 9)]));
    let ahead = harness.session_view().ahead.unwrap();
    assert_eq!(ahead.script.as_ref().map(|row| row.call_id), Some(SCRIPT));
    assert_eq!(ahead.children[0].call_id, CALL);
    assert_eq!((ahead.tag, ahead.running_total()), (101, 3));
    assert!(ahead.approvals.is_empty());
    assert_eq!(
        harness.session_view().head_seq,
        0,
        "a read verifies nothing"
    );

    let events = log.take(8);
    feed(&mut harness, sub, events);
    let ahead = harness.session_view().ahead.unwrap();
    assert_eq!((ahead.script.as_ref(), ahead.children.len()), (None, 1));
    let events = log.take(1);
    feed(&mut harness, sub, events);
    assert_eq!(harness.session_view().ahead, None);
}

#[test]
fn a_waiting_call_is_not_counted_as_running() {
    let (mut harness, _, corr) = join(100);
    let effects = harness.reply(corr, list(vec![waiting(APPROVAL, CALL, 90)]));
    let corr = open_read(&effects).expect("the running script is read");
    harness.reply(corr, open_page(101, 80, 3, &[(CALL, 89), (OLD_CALL, 95)]));
    let ahead = harness.session_view().ahead.unwrap();
    let running: Vec<_> = ahead.running().map(|row| row.call_id).collect();
    assert_eq!((running, ahead.running_total()), (vec![OLD_CALL], 2));
    assert_eq!(ahead.approvals.len(), 1);
}

#[test]
fn the_running_script_is_read_again_only_when_it_may_have_changed() {
    let (mut harness, sub, corr) = join_running(100);
    // Reports during a read neither repeat nor cancel it.
    let effects = harness.push(sub, status(0, None, 101));
    assert_eq!(open_read(&effects), None);
    harness.reply(corr, open_page(101, 80, 1, &[(CALL, 90)]));
    assert!(harness.session_view().ahead.is_some());
    let effects = harness.push(sub, status(0, None, 102));
    assert_eq!(open_read(&effects), None);
    let effects = harness.push(sub, status(0, None, 200));
    let corr = open_read(&effects).expect("the log moved on");
    let effects = harness.reply(
        corr,
        ServerBody::OpenScriptPage(OpenScriptPage { open: None }),
    );
    assert_eq!(open_read(&effects), None);
    assert_eq!(harness.session_view().ahead, None);

    let effects = harness.push(sub, status(1, Some(APPROVAL), 201));
    let corr = listing(&effects).expect("an approval waits");
    let effects = harness.reply(corr, list(vec![waiting(APPROVAL, CALL, 201)]));
    let corr = open_read(&effects).expect("the status changed");
    harness.reply(corr, open_page(201, 150, 1, &[(CALL, 199)]));
    let mut idle = status(0, None, 210);
    if let ServerBody::SessionStatusPush(push) = &mut idle {
        push.status = SessionStatus::IDLE;
    }
    harness.push(sub, idle);
    assert_eq!(harness.session_view().ahead, None);
}

#[test]
fn lagging_again_rereads_and_ignores_the_earlier_reply() {
    let mut log = Log::new();
    let seq = log.waiting_seq;
    let (mut harness, sub, first) = join(seq);
    let events = log.take(3);
    feed(&mut harness, sub, events);
    let effects = harness.push(
        sub,
        ServerBody::SubscriptionReset(SubscriptionReset {
            reason: ResetReason::LAGGED,
            resume_from: 4,
        }),
    );
    let (sub, effects) = subscribed(&mut harness, &effects, seq);
    let second = listing(&effects).expect("the approvals are read again");
    // The reply made for the dead subscription.
    harness.reply(first, list(vec![waiting(OLD_APPROVAL, OLD_CALL, 5)]));
    assert_eq!(shown(&harness), (vec![], vec![]));
    harness.reply(second, list(vec![waiting(APPROVAL, CALL, seq)]));
    assert_eq!(shown(&harness), (vec![], vec![APPROVAL]));
    assert_eq!(harness.session_view().head_seq, 3);
    let events = log.take(7);
    feed(&mut harness, sub, events);
    assert_eq!(shown(&harness), (vec![APPROVAL], vec![]));
}

#[test]
fn an_answer_from_another_client_is_not_undone_by_replay() {
    let mut log = Log::new();
    let seq = log.waiting_seq;
    let (mut harness, sub, corr) = join(seq);
    harness.reply(corr, list(vec![waiting(APPROVAL, CALL, seq)]));
    // Another client answered: nothing waits at the head after the resolution.
    harness.push(sub, status(0, None, seq + 1));
    assert_eq!(shown(&harness), (vec![], vec![]));
    let events = log.take(10);
    feed(&mut harness, sub, events);
    // The verified card exists but does not ask again.
    assert_eq!(shown(&harness), (vec![], vec![]));
    let view = harness.session_view();
    let (_, call) = view.tool_call(CALL).unwrap();
    assert!(call.approval.as_ref().unwrap().answered_ahead);

    let resolved = log
        .chain
        .event(approval_resolved(APPROVAL, CALL, RecordOutcome::Approved));
    let effects = feed(
        &mut harness,
        sub,
        vec![resolved, log.chain.event(started(CALL))],
    );
    assert!(
        !events_failed(&effects),
        "the durable answer still verifies: {effects:?}"
    );
    harness.push(sub, ServerBody::Live(Live { next: seq + 3 }));
    assert_eq!(harness.session_view().sync, SyncState::Live);
    assert_eq!(shown(&harness), (vec![], vec![]));
}

fn events_failed(effects: &[Effect]) -> bool {
    events(effects)
        .iter()
        .any(|event| matches!(event, ClientEvent::IntegrityFailed { .. }))
}

#[test]
fn an_answered_card_already_replayed_stops_asking() {
    let mut log = Log::new();
    let seq = log.waiting_seq;
    // The head has moved past the request by the time replay shows its card.
    let (mut harness, sub, corr) = join(seq + 40);
    let events = log.take(10);
    feed(&mut harness, sub, events);
    assert_eq!(shown(&harness), (vec![APPROVAL], vec![]));
    let later = ApprovalId::from_bytes([70; 16]);
    harness.reply(corr, list(vec![waiting(later, OLD_CALL, seq + 30)]));
    assert_eq!(shown(&harness), (vec![], vec![later]));
}

#[test]
fn this_clients_answer_closes_the_card_and_a_stale_page_cannot_reopen_it() {
    let seq = Log::new().waiting_seq;
    let (mut harness, sub, corr) = join(seq);
    let effects = harness.reply(corr, list(vec![waiting(APPROVAL, CALL, seq)]));
    let scripts = open_read(&effects).unwrap();
    let other = ApprovalId::from_bytes([71; 16]);
    // Another approval arrives, so the listing is read again after the read in flight.
    let effects = harness.push(sub, status(2, Some(APPROVAL), seq + 5));
    assert_eq!(listing(&effects), None);
    let effects = harness.reply(
        scripts,
        ServerBody::OpenScriptPage(OpenScriptPage { open: None }),
    );
    let reread = listing(&effects).expect("the listing is read again");
    let (_, effects) = harness.intent(Intent::Mutate(Mutation::RespondApproval {
        session: qsession(),
        approval: APPROVAL,
        decision: ApprovalDecision::Deny {
            reason: String::new(),
        },
        remember: None,
    }));
    let respond = sends(&effects)
        .into_iter()
        .find(|frame| matches!(frame.body, ClientBody::RespondApproval(_)))
        .unwrap()
        .parts
        .corr;
    harness.reply(
        respond,
        ServerBody::ApprovalResponded(ApprovalResponded {
            approval_id: APPROVAL,
            outcome: protocol::ApprovalOutcome::DENIED,
            by: WireActor::Device(DEVICE_B),
            resolved_seq: seq + 6,
            replayed: protocol::Replayed::No,
        }),
    );
    assert_eq!(shown(&harness), (vec![], vec![]));
    // The listing was made before the answer and still names it.
    harness.reply(
        reread,
        list(vec![
            waiting(other, OLD_CALL, seq + 5),
            waiting(APPROVAL, CALL, seq),
        ]),
    );
    assert_eq!(shown(&harness), (vec![], vec![other]));
}

#[test]
fn a_page_older_than_the_verified_head_adds_nothing() {
    let mut log = Log::new();
    let seq = log.waiting_seq;
    let (mut harness, sub, corr) = join(seq + 2);
    let mut events = log.take(10);
    events.push(
        log.chain
            .event(approval_resolved(APPROVAL, CALL, RecordOutcome::Approved)),
    );
    events.push(log.chain.event(started(CALL)));
    feed(&mut harness, sub, events);
    harness.reply(corr, list(vec![waiting(APPROVAL, CALL, seq)]));
    assert_eq!(shown(&harness), (vec![], vec![]));
    assert_eq!(harness.session_view().ahead, None);
}

#[test]
fn a_delayed_delta_of_a_call_ahead_or_closed_is_dropped_quietly() {
    let mut log = Log::new();
    let seq = log.waiting_seq;
    let (mut harness, sub, corr) = join(seq);
    harness.reply(corr, list(vec![waiting(APPROVAL, CALL, seq)]));
    let gap = |call| {
        ServerBody::DeltaGap(protocol::DeltaGap {
            target: GapTarget::ToolOutput(call),
        })
    };
    let effects = harness.push(sub, gap(CALL));
    assert!(events(&effects).is_empty(), "{effects:?}");
    let events_page = log.take(8);
    feed(&mut harness, sub, events_page);
    let effects = harness.push(sub, gap(OLD_CALL));
    assert!(events(&effects).is_empty(), "{effects:?}");
    // A call nobody knows is still a protocol fault.
    let effects = harness.push(sub, gap(SCRIPT));
    assert!(matches!(
        events(&effects).as_slice(),
        [ClientEvent::Protocol { .. }]
    ));
}

#[test]
fn losing_the_connection_or_going_live_drops_the_overlay() {
    let mut log = Log::new();
    let seq = log.waiting_seq;
    let (mut harness, _, corr) = join(seq);
    harness.reply(corr, list(vec![waiting(APPROVAL, CALL, seq)]));
    harness.transport(TransportEvent::Closed);
    assert_eq!(shown(&harness), (vec![], vec![]));

    let (mut harness, sub, corr) = join(seq);
    harness.reply(corr, list(vec![waiting(APPROVAL, CALL, seq)]));
    let events = log.take(10);
    feed(&mut harness, sub, events);
    let effects = harness.push(sub, ServerBody::Live(Live { next: seq + 1 }));
    assert_eq!(listing(&effects), None);
    assert_eq!(shown(&harness), (vec![APPROVAL], vec![]));
}
