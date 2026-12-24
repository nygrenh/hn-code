//! Plans through the endpoint: the attention entry, answers, races, replays and bad input.

use event_records::EventBody;
use id_base::{IdempotencyKey, PlanId, SessionId, TurnId};
use protocol::{
    AttentionState, ClientBody, DeltaMode, ErrorCode, ErrorDetail, NotFoundEntity, PlanAnswerW,
    PlanDecisionW, PlanOutcome, PlanResponded, PlanStart, PreconditionCurrent, Replayed,
    RespondPlan, ServerBody, SubId, WireActor, WireCodec, WireError,
};

use crate::{
    approvals::{attention, script_round, state, transition},
    client::{Client, error},
    fixture::{Master, bounded, text_round},
    key, session_in,
    streaming::{body, events_until, subscribe, subscribed},
    turn,
};

const EVENTS: SubId = SubId(12);

struct Ready {
    session: SessionId,
    plan: PlanId,
    leaf: TurnId,
}

/// Runs a planning turn and waits until its plan is in the attention feed.
async fn ready(master: &Master, client: &mut Client) -> Ready {
    let provider = &master.factory.provider;
    provider.push(script_round("call-1", &["plan:Add retry"]));
    provider.push(text_round("here is the plan"));
    provider.push(text_round("done"));
    let session = session_in(master, client, protocol::Mode::PLAN).await;
    attention(client, None).await;
    match client.request(turn(session, "plan it")).await {
        ServerBody::Enqueued(_) => {}
        other => panic!("not enqueued: {other:?}"),
    }
    let entry = transition(client, session, |entry| {
        matches!(state(entry), AttentionState::PlanReady { .. })
    })
    .await;
    match state(&entry) {
        AttentionState::PlanReady {
            plan_id,
            turn_id: Some(leaf),
            title,
        } => {
            assert_eq!(title, "Add retry");
            Ready {
                session,
                plan: plan_id,
                leaf,
            }
        }
        other => panic!("expected plan_ready, got {other:?}"),
    }
}

impl Ready {
    fn request(&self, answer: PlanAnswerW, key: IdempotencyKey) -> ClientBody {
        ClientBody::RespondPlan(RespondPlan {
            session_id: self.session,
            plan_id: self.plan,
            expected_leaf: self.leaf,
            answer,
            idempotency_key: key,
        })
    }
}

fn accept(start: PlanStart) -> PlanAnswerW {
    PlanAnswerW::Accept { start, note: None }
}

fn responded(body: ServerBody) -> PlanResponded {
    match body {
        ServerBody::PlanResponded(responded) => responded,
        other => panic!("not answered: {other:?}"),
    }
}

fn refusal(error: &WireError) -> PreconditionCurrent {
    assert_eq!(error.code, ErrorCode::PRECONDITION_FAILED);
    let Some(ErrorDetail::PreconditionFailed { current }) = error.detail().unwrap() else {
        panic!("expected precondition_failed, got {error:?}");
    };
    PreconditionCurrent::from_open(&current)
        .unwrap()
        .expect("a known state")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rejection_names_the_device_clears_attention_and_is_replayed() {
    bounded(async {
        let master = Master::start().await;
        let mut a = Client::paired(&master, WireCodec::Postcard).await;
        let ready = ready(&master, &mut a).await;
        let mut b = Client::paired(&master, WireCodec::Json).await;
        let snapshot = attention(&mut b, None).await;
        assert!(snapshot.iter().any(|entry| matches!(
            state(entry),
            AttentionState::PlanReady { plan_id, .. } if plan_id == ready.plan
        )));

        let key = key();
        let reject = || ready.request(PlanAnswerW::Reject, key);
        let first = responded(b.request(reject()).await);
        assert_eq!(
            (first.decision, first.replayed),
            (PlanDecisionW::Rejected, Replayed::No)
        );
        let again = responded(b.request(reject()).await);
        assert_eq!(
            (again.decision, again.replayed),
            (PlanDecisionW::Rejected, Replayed::Yes)
        );
        transition(&mut a, ready.session, |entry| {
            state(entry) == AttentionState::None
        })
        .await;

        // The same key with another answer is a conflict, not a second decision.
        let other = error(
            b.request(ready.request(accept(PlanStart::FRESH), key))
                .await,
        );
        assert_eq!(other.code, ErrorCode::IDEMPOTENCY_CONFLICT);

        let late = error(
            a.request(ready.request(PlanAnswerW::Reject, self::key()))
                .await,
        );
        let PreconditionCurrent::PlanDecided {
            outcome,
            by: Some(WireActor::Device(by)),
        } = refusal(&late)
        else {
            panic!("expected the decision, got {late:?}");
        };
        assert_eq!(outcome, PlanOutcome::REJECTED);

        // The event says who decided too, so every client shows the same.
        let request = subscribe(ready.session, None, DeltaMode::Off);
        subscribed(&mut a, EVENTS, request).await;
        let mut events = Vec::new();
        events_until(&mut a, EVENTS, &mut events, |body| {
            matches!(body, EventBody::PlanDecided(_))
        })
        .await;
        let decided = events.last().unwrap();
        let record = event_records::EncodedRecord::decode(decided.record.as_slice().to_vec());
        assert_eq!(
            record.unwrap().record().actor(),
            event_records::Actor::Device(by)
        );
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_two_clients_answering_at_once_one_is_told_why_not() {
    bounded(async {
        let master = Master::start().await;
        let mut a = Client::paired(&master, WireCodec::Postcard).await;
        let ready = ready(&master, &mut a).await;
        let mut b = Client::paired(&master, WireCodec::Json).await;
        let (one, two) = tokio::join!(
            a.request(ready.request(accept(PlanStart::CONTINUE), key())),
            b.request(ready.request(accept(PlanStart::FRESH), key())),
        );
        let (won, lost) = match (one, two) {
            (ServerBody::PlanResponded(won), ServerBody::WireError(lost))
            | (ServerBody::WireError(lost), ServerBody::PlanResponded(won)) => (won, lost),
            other => panic!("expected one winner: {other:?}"),
        };
        assert!(matches!(won.decision, PlanDecisionW::Accepted { .. }));
        assert!(matches!(
            refusal(&lost),
            PreconditionCurrent::PlanDecided {
                outcome: PlanOutcome::ACCEPTED,
                by: Some(WireActor::Device(_)),
            }
        ));

        // One turn carries the plan, whoever won.
        let request = subscribe(ready.session, None, DeltaMode::Off);
        subscribed(&mut a, EVENTS, request).await;
        let mut events = Vec::new();
        events_until(
            &mut a,
            EVENTS,
            &mut events,
            |body| matches!(body, EventBody::TurnFinished(end) if end.turn_id != ready.leaf),
        )
        .await;
        let carried = events.iter().filter(|event| {
            matches!(body(event), EventBody::TurnStarted(turn) if turn.plan_id == Some(ready.plan))
        });
        assert_eq!(carried.count(), 1);
        master.stop().await;
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bad_answers_change_nothing() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let ready = ready(&master, &mut client).await;
        let unknown_start = ready.request(accept(PlanStart::new(9)), key());
        let refused = error(client.request(unknown_start).await);
        assert!(matches!(
            refused.detail().unwrap(),
            Some(ErrorDetail::InvalidRequest { field, .. }) if field == "start"
        ));

        let mut elsewhere = Ready { ..ready };
        elsewhere.plan = PlanId::from_bytes([9; 16]);
        let request = elsewhere.request(PlanAnswerW::Reject, key());
        let refused = error(client.request(request).await);
        assert_eq!(
            refused.detail().unwrap(),
            Some(ErrorDetail::NotFound {
                entity: NotFoundEntity::PLAN
            })
        );

        let mut moved = Ready { ..ready };
        moved.leaf = TurnId::from_bytes([9; 16]);
        let request = moved.request(PlanAnswerW::Reject, key());
        let refused = error(client.request(request).await);
        assert_eq!(refusal(&refused), PreconditionCurrent::LeafMoved);

        let request = ready.request(PlanAnswerW::Reject, key());
        responded(client.request(request).await);
        master.stop().await;
    })
    .await;
}
