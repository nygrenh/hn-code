//! Outbox states, retries with the same key, and submission order.

use std::time::Duration;

use hn_code_client_state::view::{
    Delivery, Intent, IntentFailure, IntentId, IntentReply, IntentStatus, Mutation, OutboxState,
    PreconditionView, Replayed, RpcCode, RpcFailureDetail, SendPreview, StopRequest, Target,
    TurnOverrides,
};
use hn_code_client_state::{
    ClientConfig, ClientState, Effect, Entropy, Error, Input, TransportEvent,
};
use id_base::{IdempotencyKey, ProjectId, SessionId};
use protocol::{
    BusyScope, ClientBody, Corr, Enqueued, ErrorDetail, ItemKind, ItemState, ItemStateW, LaneKind,
    LaneW, ServerBody, TimeoutOp, UnixMillis, WireActor, WireError, WorkItemSummary,
};

use crate::common::{
    Harness, OTHER_SESSION, SESSION, disconnected, master, qsession, sends, statuses,
};
use hn_code_client_state::view::Q;

fn turn_in(session: SessionId, text: &str) -> Intent {
    Intent::Mutate(Mutation::SendTurn {
        session: Q::new(master(), session),
        markdown: text.to_owned(),
        overrides: TurnOverrides::default(),
        delivery: Delivery::NextTurn,
    })
}

fn turn(text: &str) -> Intent {
    turn_in(SESSION, text)
}

/// The `(corr, key, text)` of each turn among `effects`.
fn turns_sent(effects: &[Effect]) -> Vec<(Corr, IdempotencyKey, String)> {
    sends(effects)
        .iter()
        .filter_map(|frame| match &frame.body {
            ClientBody::EnqueueTurn(body) => {
                let protocol::MessageContent::Inline { markdown } = &body.item.content else {
                    return None;
                };
                Some((frame.parts.corr, body.idempotency_key, markdown.clone()))
            }
            _ => None,
        })
        .collect()
}

fn enqueued(replayed: protocol::Replayed) -> ServerBody {
    ServerBody::Enqueued(Enqueued {
        item: WorkItemSummary {
            item_id: id_base::ItemId::from_bytes([50; 16]),
            lane: LaneW {
                kind: LaneKind::TURN,
                key: None,
            },
            kind: ItemKind::TURN,
            position: 0,
            state: ItemStateW {
                state: ItemState::QUEUED,
                outcome: None,
            },
            revision: 1,
            delivery: Some(protocol::Delivery::NextTurn),
            overrides: Some(protocol::TurnOverrides::default()),
            preview: String::from("hi"),
            turn_id: None,
            retry_of: None,
            target: None,
            submitted_by: WireActor::Master,
            submitted_at_ms: UnixMillis(1),
            last_edited_by: None,
            updated_at_ms: UnixMillis(1),
            ext: Vec::new(),
        },
        queue_change_seq: 1,
        replayed,
    })
}

fn rpc_error(detail: &ErrorDetail, retry_after_ms: Option<u32>) -> ServerBody {
    ServerBody::WireError(WireError::new(detail, "try later", retry_after_ms).unwrap())
}

fn timeout() -> ServerBody {
    rpc_error(
        &ErrorDetail::Timeout {
            op: TimeoutOp::REQUEST,
        },
        None,
    )
}

fn reconnect(harness: &mut Harness) -> Vec<Effect> {
    harness.advance(Duration::from_secs(60));
    harness.connect_ready()
}

#[test]
fn reply_confirms_and_empties_the_outbox() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(turn("hi"));
    assert_eq!(statuses(&effects, id), [&IntentStatus::Queued]);
    let (corr, ..) = turns_sent(&effects).pop().unwrap();
    let rows = harness.state.outbox(master());
    assert_eq!(rows[0].state, OutboxState::Sent);
    assert_eq!(rows[0].send_preview, Some(SendPreview::StatusOnly));
    let effects = harness.reply(corr, enqueued(protocol::Replayed::No));
    let found = statuses(&effects, id);
    let [IntentStatus::Completed(IntentReply::Enqueued(item, Replayed::No))] = found.as_slice()
    else {
        panic!("enqueued, got {found:?}");
    };
    assert_eq!(item.preview, "hi");
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn intent_while_disconnected_waits_in_the_outbox() {
    let mut harness = Harness::new();
    harness.add_master(None);
    let (id, effects) = harness.intent(turn("queued"));
    assert_eq!(statuses(&effects, id), [&IntentStatus::Queued]);
    assert!(sends(&effects).is_empty());
    assert_eq!(
        harness.state.outbox(master())[0].state,
        OutboxState::Pending
    );
    let effects = harness.connect_ready();
    assert_eq!(turns_sent(&effects).len(), 1);
}

#[test]
fn retry_after_connection_loss_keeps_the_idempotency_key() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(turn("hi"));
    let (_, key, _) = turns_sent(&effects).pop().unwrap();

    let effects = harness.transport(TransportEvent::Closed);
    assert_eq!(statuses(&effects, id), [&IntentStatus::Uncertain]);
    assert_eq!(
        harness.state.outbox(master())[0].state,
        OutboxState::Uncertain
    );

    assert_eq!(
        harness.state.outbox(master())[0].send_preview,
        Some(SendPreview::StatusOnly)
    );
    let effects = reconnect(&mut harness);
    let (corr, resent_key, _) = turns_sent(&effects).pop().expect("resent");
    assert_eq!(resent_key, key);
    assert_eq!(harness.state.outbox(master())[0].attempts, 2);

    assert_eq!(
        harness.state.outbox(master())[0].send_preview,
        Some(SendPreview::StatusOnly)
    );
    // The master recognises the key: the stored answer, and nothing happens twice.
    let effects = harness.reply(corr, enqueued(protocol::Replayed::Yes));
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Completed(IntentReply::Enqueued(
            _,
            Replayed::Yes
        ))]
    ));
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn retry_after_server_timeout_keeps_the_key_and_the_connection() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(turn("hi"));
    let (corr, key, _) = turns_sent(&effects).pop().unwrap();
    let effects = harness.reply(corr, timeout());
    assert_eq!(statuses(&effects, id), [&IntentStatus::Uncertain]);
    assert!(!disconnected(&effects));
    assert!(turns_sent(&effects).is_empty(), "not resent at once");
    let wake = effects
        .iter()
        .any(|effect| matches!(effect, Effect::Wake(_)));
    assert!(wake, "a retry deadline asks for a wake");

    let effects = harness.advance(Duration::from_secs(2));
    let (_, resent_key, _) = turns_sent(&effects).pop().expect("resent");
    assert_eq!(resent_key, key);
}

#[test]
fn retry_after_the_local_deadline_keeps_the_key() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(turn("hi"));
    let (_, key, _) = turns_sent(&effects).pop().unwrap();
    let effects = harness.advance(Duration::from_secs(31));
    assert_eq!(statuses(&effects, id), [&IntentStatus::Uncertain]);
    assert!(!disconnected(&effects));
    let effects = harness.advance(Duration::from_secs(2));
    assert_eq!(turns_sent(&effects).pop().unwrap().1, key);
}

#[test]
fn busy_is_retried_as_told_with_the_same_key() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(turn("hi"));
    let (corr, key, _) = turns_sent(&effects).pop().unwrap();
    let effects = harness.reply(
        corr,
        rpc_error(
            &ErrorDetail::Busy {
                scope: BusyScope::SESSION_INBOX,
            },
            Some(5_000),
        ),
    );
    assert!(statuses(&effects, id).is_empty(), "still just queued");
    assert_eq!(
        harness.state.outbox(master())[0].state,
        OutboxState::Pending
    );
    assert_eq!(
        harness.state.outbox(master())[0].send_preview,
        Some(SendPreview::StatusOnly)
    );
    assert!(turns_sent(&harness.advance(Duration::from_secs(4))).is_empty());
    let effects = harness.advance(Duration::from_secs(2));
    assert_eq!(turns_sent(&effects).pop().unwrap().1, key);
}

#[test]
fn stale_revision_is_a_conflict_with_the_current_state() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(turn("hi"));
    let (corr, ..) = turns_sent(&effects).pop().unwrap();
    let current = protocol::PreconditionCurrent::Revision(7)
        .to_open()
        .unwrap();
    let effects = harness.reply(
        corr,
        rpc_error(&ErrorDetail::PreconditionFailed { current }, None),
    );
    let found = statuses(&effects, id);
    let [IntentStatus::Failed(IntentFailure::Conflict(failure))] = found.as_slice() else {
        panic!("conflict, got {found:?}");
    };
    assert_eq!(failure.code, RpcCode::PreconditionFailed);
    assert_eq!(
        failure.detail,
        RpcFailureDetail::Precondition(PreconditionView::Revision(7))
    );
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn idempotency_conflict_and_rejection_end_the_entry() {
    let cases = [
        (
            ErrorDetail::IdempotencyConflict {
                original_kind: protocol::Kind::STOP,
            },
            true,
        ),
        (
            ErrorDetail::Unavailable {
                what: protocol::UnavailableWhat::SESSION,
            },
            false,
        ),
    ];
    for (detail, conflict) in cases {
        let mut harness = Harness::ready();
        let (id, effects) = harness.intent(turn("hi"));
        let (corr, ..) = turns_sent(&effects).pop().unwrap();
        let effects = harness.reply(corr, rpc_error(&detail, None));
        let found = statuses(&effects, id);
        match found.as_slice() {
            [IntentStatus::Failed(IntentFailure::IdempotencyConflict(_))] => assert!(conflict),
            [IntentStatus::Failed(IntentFailure::Rejected(_))] => assert!(!conflict),
            other => panic!("terminal failure, got {other:?}"),
        }
        assert!(harness.state.outbox(master()).is_empty());
    }
}

#[test]
fn resend_goes_uncertain_first_then_pending_in_intent_order() {
    let mut harness = Harness::ready();
    let (_, first) = harness.intent(turn("first"));
    let (_, second) = harness.intent(turn_in(OTHER_SESSION, "other session"));
    let first_key = turns_sent(&first)[0].1;
    let second_key = turns_sent(&second)[0].1;
    harness.transport(TransportEvent::Closed);
    harness.intent(turn("third"));
    let effects = reconnect(&mut harness);
    let sent = turns_sent(&effects);
    let order: Vec<&str> = sent.iter().map(|(_, _, text)| text.as_str()).collect();
    assert_eq!(order, ["first", "other session", "third"]);
    assert_eq!(sent[0].1, first_key);
    assert_eq!(sent[1].1, second_key);
}

#[test]
fn a_retry_waiting_on_its_timer_holds_back_later_changes_of_that_session_only() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(turn("a"));
    let (corr, ..) = turns_sent(&effects).pop().unwrap();
    harness.reply(corr, timeout());

    let (_, later) = harness.intent(turn("b"));
    assert!(turns_sent(&later).is_empty(), "b waits behind a");
    let (_, elsewhere) = harness.intent(turn_in(OTHER_SESSION, "c"));
    assert_eq!(turns_sent(&elsewhere).len(), 1, "another session is free");

    let effects = harness.advance(Duration::from_secs(2));
    let order: Vec<String> = turns_sent(&effects)
        .into_iter()
        .map(|(_, _, text)| text)
        .collect();
    assert_eq!(order, ["a", "b"]);
}

#[test]
fn pipelined_changes_keep_intent_order_on_the_wire() {
    let mut harness = Harness::new();
    harness.add_master(None);
    for text in ["one", "two", "three"] {
        harness.intent(turn(text));
    }
    let effects = harness.connect_ready();
    let order: Vec<String> = turns_sent(&effects)
        .into_iter()
        .map(|(_, _, text)| text)
        .collect();
    assert_eq!(order, ["one", "two", "three"]);
}

#[test]
fn sends_stop_at_the_inflight_cap_and_continue_as_replies_arrive() {
    let mut harness = Harness::new();
    harness.add_master(None);
    for index in 0..40 {
        harness.intent(turn(&index.to_string()));
    }
    let effects = harness.connect_ready();
    let sent = turns_sent(&effects);
    assert!(sent.len() <= 32);
    assert!(!sent.is_empty());
    let (corr, ..) = sent[0].clone();
    let effects = harness.reply(corr, enqueued(protocol::Replayed::No));
    assert_eq!(turns_sent(&effects).len(), 1);
}

#[test]
fn full_outbox_rejects_new_intents_locally() {
    let config = ClientConfig {
        max_outbox: 2,
        ..ClientConfig::default()
    };
    let mut harness = Harness::with_config(config);
    harness.add_master(None);
    harness.intent(turn("a"));
    harness.intent(turn("b"));
    let (id, effects) = harness.intent(turn("c"));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::OutboxFull)]
    );
    assert_eq!(harness.state.outbox(master()).len(), 2);
}

#[test]
fn entropy_failure_rejects_the_intent_and_queues_nothing() {
    struct NoEntropy;
    impl Entropy for NoEntropy {
        fn idempotency_key(&mut self) -> Result<IdempotencyKey, Error> {
            Err(Error::port(
                "entropy",
                std::io::Error::other("no randomness"),
            ))
        }
    }
    let mut state = ClientState::new(ClientConfig::default(), Box::new(NoEntropy));
    let now = std::time::Instant::now();
    state.handle(
        now,
        Input::AddMaster(hn_code_client_state::view::MasterSpec {
            id: master(),
            label: String::new(),
            endpoints: Vec::new(),
            auto_connect: false,
            ticket: None,
            state: hn_code_client_state::MasterState::Active,
        }),
    );
    let id = IntentId::new(1);
    let effects = state.handle(now, Input::Intent(id, turn("x")));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::EntropyUnavailable)]
    );
    assert!(state.outbox(master()).is_empty());
}

#[test]
fn encode_failure_fails_the_entry_instead_of_hanging() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(turn("hi"));
    let (corr, ..) = turns_sent(&effects).pop().unwrap();
    let conn = harness.conn();
    let effects = harness.input(Input::EncodeFailed {
        master: master(),
        conn,
        corr,
    });
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::TooLarge)]
    );
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn entries_unconfirmed_for_too_long_are_abandoned() {
    let mut harness = Harness::new();
    harness.add_master(None);
    let (id, _) = harness.intent(turn("old"));
    let effects = harness.advance(Duration::from_secs(25 * 60 * 60));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::Abandoned)]
    );
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn revoked_master_fails_unconfirmed_changes_and_new_ones() {
    let mut harness = Harness::ready();
    let (id, _) = harness.intent(turn("hi"));
    let effects = harness.notice(ServerBody::Goodbye(protocol::Goodbye {
        reason: protocol::GoodbyeReason::REVOKED,
        message: String::new(),
        retry_after_ms: None,
    }));
    assert!(
        statuses(&effects, id)
            .iter()
            .any(|status| **status == IntentStatus::Failed(IntentFailure::MasterUnavailable))
    );
    let (id, effects) = harness.intent(turn("later"));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::MasterUnavailable)]
    );
}

#[test]
fn stop_and_create_session_lower_to_their_dtos() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(Intent::Mutate(Mutation::Stop {
        session: qsession(),
        request: StopRequest::RunningTurn,
    }));
    assert!(matches!(
        sends(&effects)[0].body,
        ClientBody::Stop(protocol::Stop {
            scope: protocol::StopScope::RunningTurn,
            ..
        })
    ));
    let (_, effects) = harness.intent(Intent::Mutate(Mutation::CreateSession {
        project: Q::new(master(), ProjectId::from_bytes([3; 16])),
        title: Some(String::from("t")),
        policy: None,
    }));
    assert!(matches!(
        sends(&effects)[0].body,
        ClientBody::CreateSession(_)
    ));
}

#[test]
fn identical_fresh_sends_get_distinct_bounded_utf8_previews() {
    let mut harness = Harness::new();
    harness.add_master(None);
    let text = "é".repeat(protocol::MAX_PREVIEW / 2 - 1) + "🦀remainder";
    let (a, _) = harness.intent(turn(&text));
    let (b, _) = harness.intent(turn(&text));
    let rows = harness.state.outbox(master());
    assert_eq!(rows.len(), 2);
    assert_eq!([rows[0].intent, rows[1].intent], [a, b]);
    assert_ne!(a, b);
    let debug = format!("{rows:?}");
    assert!(debug.contains("text_bytes"));
    assert!(!debug.contains("éé"));
    for row in rows {
        assert_eq!(row.target, Target::Session(qsession()));
        let Some(SendPreview::Unsent(preview)) = row.send_preview else {
            panic!("expected preview for a fresh local send");
        };
        assert_eq!(preview.len(), protocol::MAX_PREVIEW - 2);
        assert!(text.starts_with(&preview));
    }
}

#[test]
fn distinct_session_and_item_stop_targets_survive_other_pending_actions() {
    use hn_code_client_state::view::{MutationKind, PendingState};

    let mut harness = Harness::new();
    harness.add_master(None);
    let session = qsession();
    let item = crate::fixtures::item_id(55);
    let (stop, _) = harness.mutate(Mutation::Stop {
        session,
        request: StopRequest::RunningTurn,
    });
    let (item_stop, _) = harness.mutate(Mutation::Stop {
        session,
        request: StopRequest::Item(item),
    });
    let (send, _) = harness.intent(turn("later"));
    let (rename, _) = harness.mutate(Mutation::RenameSession {
        session,
        title: "other".into(),
    });
    let pending = harness
        .state
        .requests()
        .pending_for(Target::Session(session))
        .unwrap();
    assert_eq!(pending.intent, rename);
    assert_eq!(pending.state, PendingState::Queued);
    let rows = harness.state.outbox(master());
    let by_id = |id| rows.iter().find(|row| row.intent == id).unwrap();
    assert_eq!(by_id(stop).kind, MutationKind::Stop);
    assert_eq!(by_id(stop).target, Target::Session(session));
    assert_eq!(
        by_id(item_stop).target,
        Target::Queue(Q::new(master(), item))
    );
    assert_eq!(by_id(send).kind, MutationKind::SendTurn);
    assert_eq!(by_id(rename).send_preview, None);
}
