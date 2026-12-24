//! The S3-2 §7.3 approval row through the endpoint: first writer wins across two clients,
//! Stop resolves `cancelled_by_stop`, a restart resolves `interrupted`, reconnect replay,
//! late answers fail `precondition_failed{approval_resolved}`; the attention feed.

use agent::{FinishReason, ModelEvent, ProviderCallId, ToolName};
use event_records::{ApprovalOutcome, EventBody};
use id_base::{ApprovalId, SessionId};
use protocol::{
    ApprovalFilter, ApprovalState, AttentionCursor, AttentionEntryW, AttentionState, ClientBody,
    Decision, DeltaMode, ErrorCode, ErrorDetail, ListApprovals, Page, PreconditionCurrent,
    RespondApproval, ServerBody, Stop, StopScope, SubId, SubscribeAttention, WireActor, WireCodec,
};

use crate::{
    client::{Client, error},
    fixture::{Master, Step, bounded, text_round},
    key, session_in,
    streaming::{body, events_until, subscribe, subscribed},
    turn,
};

const ATTENTION: SubId = SubId(11);
const EVENTS: SubId = SubId(12);

/// A round whose script runs `make test` once.
pub(crate) fn tool_round(id: &str) -> Vec<Step> {
    script_round(id, &["make test"])
}

/// A round whose script runs every command concurrently; `plan:` and a title proposes a plan.
pub(crate) fn script_round(id: &str, commands: &[&str]) -> Vec<Step> {
    let call_id = ProviderCallId::try_new(id).unwrap();
    vec![
        Step::Event(ModelEvent::ToolCallStart {
            call_id: call_id.clone(),
            name: ToolName::try_new("run_script").unwrap(),
        }),
        Step::Event(ModelEvent::ToolArgsDelta {
            call_id: call_id.clone(),
            json: format!("{{\"code\":\"{}\"}}", commands.join("\\n")),
        }),
        Step::Event(ModelEvent::ToolCallEnd { call_id }),
        Step::Event(ModelEvent::Finish {
            reason: FinishReason::ToolUse,
        }),
    ]
}

pub(crate) fn state(entry: &AttentionEntryW) -> AttentionState {
    AttentionState::from_open(&entry.state)
        .unwrap()
        .expect("a known state")
}

/// Subscribes to attention and returns the snapshot entries up to `Live`.
pub(crate) async fn attention(
    client: &mut Client,
    from: Option<AttentionCursor>,
) -> Vec<AttentionEntryW> {
    subscribed(
        client,
        ATTENTION,
        ClientBody::SubscribeAttention(SubscribeAttention { from }),
    )
    .await;
    let mut entries = Vec::new();
    loop {
        match client.push(ATTENTION).await {
            ServerBody::AttentionSnapshotPage(page) => {
                entries.extend(page.entries);
                if page.page == Page::Last {
                    assert!(page.cursor.seq > 0, "the snapshot carries its cursor");
                }
            }
            ServerBody::AttentionChanges(changes) => entries.extend(changes.entries),
            ServerBody::Live(_) => return entries,
            other => panic!("unexpected attention frame: {other:?}"),
        }
    }
}

/// The first attention transition of `session` that `wanted` accepts.
pub(crate) async fn transition(
    client: &mut Client,
    session: SessionId,
    wanted: impl Fn(&AttentionEntryW) -> bool,
) -> AttentionEntryW {
    loop {
        if let ServerBody::AttentionChanges(changes) = client.push(ATTENTION).await {
            let mut seq = 0;
            for entry in changes.entries {
                assert!(entry.seq > seq, "transitions arrive in seq order");
                seq = entry.seq;
                if entry.session_id == session && wanted(&entry) {
                    return entry;
                }
            }
        }
    }
}

pub(crate) fn awaiting(entry: &AttentionEntryW) -> Option<ApprovalId> {
    match state(entry) {
        AttentionState::AwaitingApproval { approval_id, .. } => Some(approval_id),
        _ => None,
    }
}

fn respond(session: SessionId, approval: ApprovalId, decision: Decision) -> ClientBody {
    ClientBody::RespondApproval(RespondApproval {
        session_id: session,
        approval_id: approval,
        decision,
        remember: None,
        idempotency_key: key(),
    })
}

fn approval_resolved(error: &protocol::WireError) -> (ApprovalState, Option<WireActor>) {
    assert_eq!(error.code, ErrorCode::PRECONDITION_FAILED);
    let Some(ErrorDetail::PreconditionFailed { current }) = error.detail().unwrap() else {
        panic!("expected precondition_failed, got {error:?}");
    };
    match PreconditionCurrent::from_open(&current).unwrap() {
        Some(PreconditionCurrent::ApprovalResolved { outcome, by }) => (outcome, by),
        other => panic!("expected approval_resolved, got {other:?}"),
    }
}

/// Starts an Agent-mode turn that waits for approval; returns the session and approval.
async fn awaiting_approval(master: &Master, client: &mut Client) -> (SessionId, ApprovalId) {
    master.factory.provider.push(tool_round("call-1"));
    master.factory.provider.push(text_round("done"));
    let session = session_in(master, client, protocol::Mode::AGENT).await;
    attention(client, None).await;
    match client.request(turn(session, "run the tests")).await {
        ServerBody::Enqueued(_) => {}
        other => panic!("not enqueued: {other:?}"),
    }
    let entry = transition(client, session, |entry| awaiting(entry).is_some()).await;
    match state(&entry) {
        AttentionState::AwaitingApproval {
            tool, args_preview, ..
        } => {
            assert_eq!(tool, "run_command");
            assert!(args_preview.contains("make test"));
        }
        other => panic!("expected awaiting_approval, got {other:?}"),
    }
    assert_eq!(entry.resolved, None);
    (session, awaiting(&entry).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_answer_wins_every_client_learns_it_and_a_late_answer_is_refused() {
    bounded(async {
        let master = Master::start().await;
        let mut a = Client::paired(&master, WireCodec::Postcard).await;
        let (session, approval) = awaiting_approval(&master, &mut a).await;
        let mut b = Client::paired(&master, WireCodec::Json).await;
        let snapshot = attention(&mut b, None).await;
        let pending = snapshot
            .iter()
            .find(|entry| entry.session_id == session)
            .expect("the snapshot holds the pending approval");
        assert_eq!(awaiting(pending), Some(approval));
        let awaited_seq = pending.seq;

        let listed = match b
            .request(ClientBody::ListApprovals(ListApprovals {
                session_id: None,
                state: ApprovalFilter::Pending,
                before: None,
                limit: 10,
            }))
            .await
        {
            ServerBody::ApprovalList(list) => list.approvals,
            other => panic!("not listed: {other:?}"),
        };
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].approval_id, approval);
        assert_eq!(listed[0].state, ApprovalState::PENDING);
        assert_eq!(listed[0].tool, "run_command");

        let answered = match b
            .request(respond(session, approval, Decision::Approve))
            .await
        {
            ServerBody::ApprovalResponded(answered) => answered,
            other => panic!("not answered: {other:?}"),
        };
        assert_eq!(answered.outcome, protocol::ApprovalOutcome::APPROVED);
        let WireActor::Device(b_device) = answered.by else {
            panic!("a device answered");
        };

        let resolved = transition(&mut a, session, |entry| entry.resolved.is_some()).await;
        let announced = resolved.resolved.unwrap();
        assert_eq!(announced.approval_id, approval);
        assert_eq!(announced.outcome, ApprovalState::APPROVED);
        assert_eq!(announced.by, Some(WireActor::Device(b_device)));

        let late = error(
            a.request(respond(session, approval, Decision::Approve))
                .await,
        );
        assert_eq!(
            approval_resolved(&late),
            (ApprovalState::APPROVED, Some(WireActor::Device(b_device)))
        );

        // A reconnecting client replays the session's newer attention state, which is no
        // longer the approval, and the resolution itself from the events.
        let mut c = Client::paired(&master, WireCodec::Postcard).await;
        let replayed = attention(&mut c, Some(AttentionCursor { seq: awaited_seq })).await;
        let current = replayed
            .iter()
            .rfind(|entry| entry.session_id == session)
            .expect("the session moved on");
        assert!(current.seq > awaited_seq);
        assert_eq!(awaiting(current), None);
        subscribed(&mut c, EVENTS, subscribe(session, None, DeltaMode::Off)).await;
        let mut events = Vec::new();
        events_until(&mut c, EVENTS, &mut events, |body| {
            matches!(body, EventBody::TurnFinished(_))
        })
        .await;
        assert!(events.iter().any(|event| matches!(
            body(event),
            EventBody::ApprovalResolved(resolved)
                if resolved.approval_id == approval && resolved.outcome == ApprovalOutcome::Approved
        )));
        assert_eq!(
            master
                .tool
                .invoked
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_resolves_a_pending_approval_as_cancelled_by_stop() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (session, approval) = awaiting_approval(&master, &mut client).await;
        match client
            .request(ClientBody::Stop(Stop {
                session_id: session,
                scope: StopScope::RunningTurn,
                idempotency_key: key(),
            }))
            .await
        {
            ServerBody::StopAccepted(_) => {}
            other => panic!("not stopped: {other:?}"),
        }
        let resolved = transition(&mut client, session, |entry| entry.resolved.is_some()).await;
        let announced = resolved.resolved.unwrap();
        assert_eq!(announced.approval_id, approval);
        assert_eq!(announced.outcome, ApprovalState::CANCELLED_BY_STOP);
        let late = error(
            client
                .request(respond(
                    session,
                    approval,
                    Decision::Deny {
                        reason: String::from("too late"),
                    },
                ))
                .await,
        );
        assert_eq!(approval_resolved(&late).0, ApprovalState::CANCELLED_BY_STOP);
        assert_eq!(
            master
                .tool
                .invoked
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_resolves_a_pending_approval_as_interrupted() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (session, approval) = awaiting_approval(&master, &mut client).await;
        drop(client);
        let master = master.restart().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let late = error(
            client
                .request(respond(session, approval, Decision::Approve))
                .await,
        );
        assert_eq!(approval_resolved(&late).0, ApprovalState::INTERRUPTED);
        let recent = match client
            .request(ClientBody::ListApprovals(ListApprovals {
                session_id: Some(session),
                state: ApprovalFilter::Recent,
                before: None,
                limit: 10,
            }))
            .await
        {
            ServerBody::ApprovalList(list) => list.approvals,
            other => panic!("not listed: {other:?}"),
        };
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].state, ApprovalState::INTERRUPTED);
        let pending = match client
            .request(ClientBody::ListApprovals(ListApprovals {
                session_id: None,
                state: ApprovalFilter::Pending,
                before: None,
                limit: 10,
            }))
            .await
        {
            ServerBody::ApprovalList(list) => list.approvals,
            other => panic!("not listed: {other:?}"),
        };
        assert!(pending.is_empty());
        subscribed(
            &mut client,
            EVENTS,
            subscribe(session, None, DeltaMode::Off),
        )
        .await;
        let mut events = Vec::new();
        events_until(&mut client, EVENTS, &mut events, |body| {
            matches!(body, EventBody::ApprovalResolved(_))
        })
        .await;
        assert!(matches!(
            events.last().map(body),
            Some(EventBody::ApprovalResolved(resolved))
                if resolved.outcome == ApprovalOutcome::Interrupted
        ));
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attention_replays_a_snapshot_then_streams_live_transitions() {
    bounded(async {
        let master = Master::start().await;
        master.factory.provider.push(text_round("first"));
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session_in(&master, &mut client, protocol::Mode::ASK).await;
        attention(&mut client, None).await;
        client.request(turn(session, "one")).await;
        let finished = transition(&mut client, session, |entry| {
            matches!(state(entry), AttentionState::TurnFinished { .. })
        })
        .await;

        let mut late = Client::paired(&master, WireCodec::Json).await;
        let snapshot = attention(&mut late, None).await;
        assert!(snapshot.iter().any(|entry| entry.seq == finished.seq
            && matches!(state(entry), AttentionState::TurnFinished { .. })));
        late.request(turn(session, "two")).await;
        let next = transition(&mut late, session, |entry| {
            matches!(state(entry), AttentionState::TurnFinished { .. })
        })
        .await;
        assert!(
            next.seq > finished.seq,
            "a live transition follows the snapshot"
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_remembered_rule_is_listed_in_the_session_detail() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let (session, approval) = awaiting_approval(&master, &mut client).await;
        let remember = protocol::AllowRuleSpecW {
            tool: String::from("run_command"),
            effect: protocol::ToolEffect::RUN_PROCESS,
            matcher: protocol::RuleMatcher::Any.to_open().unwrap(),
            environment: None,
        };
        let mut answer = respond(session, approval, Decision::Approve);
        if let ClientBody::RespondApproval(body) = &mut answer {
            body.remember = Some(remember);
        }
        match client.request(answer).await {
            ServerBody::ApprovalResponded(_) => {}
            other => panic!("not answered: {other:?}"),
        }
        let detail = match client
            .request(ClientBody::GetSession(protocol::GetSession {
                session_id: session,
            }))
            .await
        {
            ServerBody::SessionDetail(detail) => detail,
            other => panic!("no detail: {other:?}"),
        };
        assert!(detail.head_hash.is_some());
        assert!(detail.active_leaf.is_some());
        assert_eq!(detail.policy.allow_rules.len(), 1);
        assert_eq!(detail.policy.allow_rules[0].tool, "run_command");
        assert_eq!(
            detail.policy.allow_rules[0].effect,
            protocol::ToolEffect::RUN_PROCESS
        );
        let readout = master.runtime.session_readout(session).await.unwrap();
        let ids: Vec<_> = readout.allow_rules.iter().map(|r| r.rule.id).collect();
        assert_eq!(
            vec![detail.policy.allow_rules[0].rule_id],
            ids,
            "the wire rule id is the session policy's rule id"
        );
        master.stop().await;
    })
    .await;
}
