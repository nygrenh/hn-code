//! Plans from the event chain: where each stands, who decided, and answers to them.

use std::time::Duration;

use event_records::{
    Actor as RecordActor, AutoHold, ExtList, Mode as RecordMode, PlanDecided,
    PlanDecision as RecordDecision, PlanProposed, PlanStart as RecordStart, TurnOrigin,
    TurnStarted,
};
use hn_code_client_state::{
    TransportEvent,
    view::{
        Actor, IntegrityFault, IntentFailure, IntentReply, IntentStatus, Mutation, PlanAnswer,
        PlanDecision, PlanOutcome, PlanRefusal, PlanStanding, PlanStart, ProjectionState, Replayed,
        SessionChange,
    },
};
use id_base::{ItemId, PlanId, ToolCallId, TurnId};
use protocol::{
    Archived, Availability, ClientBody, PlanAnswerW, PlanDecisionW, PlanResponded,
    PreconditionCurrent, ServerBody, SessionEvents, SessionFlags, SessionStatus, SessionStatusPush,
    SubId, WireActor, WireEvent,
};

use crate::branches::set_leaf;
use crate::common::{Chain, Harness, SESSION, master, qsession, session_changes, statuses};
use crate::fixtures::{item_id, precondition, request};
use crate::tool_events::DEVICE_B;

const fn turn(byte: u8) -> TurnId {
    TurnId::from_bytes([byte; 16])
}

const fn plan(byte: u8) -> PlanId {
    PlanId::from_bytes([byte; 16])
}

/// A session whose events a scripted master sends one by one.
struct Script {
    harness: Harness,
    sub: SubId,
    chain: Chain,
    sent: Vec<WireEvent>,
}

impl Script {
    fn new() -> Self {
        let mut harness = Harness::ready();
        let sub = harness.open_session();
        let mut script = Self {
            harness,
            sub,
            chain: Chain::new(SESSION),
            sent: Vec::new(),
        };
        let genesis = script.chain.genesis(master());
        script.send(genesis);
        script
    }

    fn send(&mut self, event: WireEvent) -> Vec<SessionChange> {
        self.sent.push(event.clone());
        let events = SessionEvents {
            events: vec![event],
        };
        let effects = self
            .harness
            .push(self.sub, ServerBody::SessionEvents(events));
        session_changes(&effects).into_iter().cloned().collect()
    }

    fn turn(&mut self, id: u8, parent: Option<u8>, item: ItemId, carries: Option<PlanId>) {
        let event = self.chain.event(
            TurnStarted {
                turn_id: turn(id),
                item_id: item,
                parent_turn_id: parent.map(turn),
                supersedes_turn_id: None,
                origin: TurnOrigin::New,
                retry_of_item: None,
                profile_id: None,
                provider_kind: "openai".try_into().unwrap(),
                model: "gpt".try_into().unwrap(),
                mode: RecordMode::Agent,
                context_root_id: None,
                auto_hold: AutoHold::None,
                plan_id: carries,
                ext: ExtList::empty(),
            }
            .into(),
        );
        self.send(event);
    }

    fn propose(&mut self, id: u8, turn_id: u8, revises: Option<u8>) -> Vec<SessionChange> {
        let event = self.chain.event(
            PlanProposed {
                plan_id: plan(id),
                turn_id: turn(turn_id),
                tool_call_id: ToolCallId::from_bytes([id; 16]),
                revises_plan_id: revises.map(plan),
                title: format!("Plan {id}").as_str().try_into().unwrap(),
                body: format!("1. Step of {id}.").as_str().try_into().unwrap(),
                ext: ExtList::empty(),
            }
            .into(),
        );
        self.send(event)
    }

    fn decide(&mut self, id: u8, leaf: u8, accepted: Option<ItemId>) -> Vec<SessionChange> {
        let event = self.chain.event_by(
            PlanDecided {
                plan_id: plan(id),
                leaf_turn_id: turn(leaf),
                decision: if accepted.is_some() {
                    RecordDecision::Accepted
                } else {
                    RecordDecision::Rejected
                },
                start: accepted.map(|_| RecordStart::Continue),
                start_item_id: accepted,
                ext: ExtList::empty(),
            }
            .into(),
            RecordActor::Device(DEVICE_B),
        );
        self.send(event)
    }

    fn switch_to(&mut self, leaf: u8) {
        let event = set_leaf(&mut self.chain, turn(leaf));
        self.send(event);
    }

    /// The master's status with the plan it says waits.
    fn status(&mut self, waiting: Option<u8>) {
        let push = SessionStatusPush {
            status: SessionStatus::IDLE,
            pending_approvals: 0,
            oldest_approval: None,
            waiting_plan: waiting.map(plan),
            open_choice: None,
            flags: SessionFlags {
                archived: Archived::No,
                unavailable: Availability::Ok,
            },
            head_seq: self.harness.session_view().head_seq,
        };
        self.harness
            .push(self.sub, ServerBody::SessionStatusPush(push));
    }

    fn standing(&self, id: u8) -> Option<PlanStanding> {
        self.harness.session_view().plan_standing(plan(id))
    }
}

/// The same table as `a_plan_stands_where_the_active_branch_puts_it` of the session core.
#[test]
fn a_plan_stands_where_the_active_branch_puts_it() {
    use PlanStanding::{Accepted, Proposed, Rejected, Superseded};
    let mut script = Script::new();
    assert_eq!(script.standing(9), None);
    script.turn(1, None, item_id(1), None);
    script.propose(1, 1, None);
    assert_eq!(script.standing(1), Some(Proposed));
    script.turn(2, Some(1), item_id(2), None);
    assert_eq!(
        script.standing(1),
        Some(Proposed),
        "talking changes nothing"
    );

    script.decide(1, 2, None);
    assert_eq!(script.standing(1), Some(Rejected));

    script.status(Some(1));
    script.decide(1, 2, Some(item_id(3)));
    assert_eq!(
        script.standing(1),
        Some(Accepted),
        "an older status does not speak about this start"
    );
    script.status(None);
    assert_eq!(script.standing(1), Some(Accepted), "its start waits");
    script.status(Some(1));
    assert_eq!(script.standing(1), Some(Proposed), "its start is gone");

    script.decide(1, 2, Some(item_id(4)));
    script.turn(4, Some(2), item_id(4), Some(plan(1)));
    assert_eq!(script.standing(1), Some(Accepted), "it runs");
    script.turn(5, Some(4), item_id(5), None);
    assert_eq!(script.standing(1), Some(Accepted), "it ran");

    script.turn(6, Some(5), item_id(6), None);
    script.propose(2, 6, None);
    assert_eq!(script.standing(1), Some(Superseded { by: plan(2) }));
    script.turn(7, Some(6), item_id(7), None);
    script.propose(3, 7, Some(2));
    assert_eq!(script.standing(2), Some(Superseded { by: plan(3) }));

    script.switch_to(6);
    assert_eq!(script.standing(2), Some(Proposed));
    assert_eq!(script.standing(3), None, "off this branch");
    script.switch_to(1);
    assert_eq!(script.standing(1), Some(Proposed), "the work is off it");
    assert_eq!(script.standing(2), None);
}

#[test]
fn text_version_and_decision_survive_a_reconnect_and_a_new_client() {
    let mut script = Script::new();
    script.turn(1, None, item_id(1), None);
    let changes = script.propose(1, 1, None);
    let proposed = SessionChange::PlanProposed {
        turn: turn(1),
        plan: plan(1),
    };
    assert_eq!(changes, [proposed]);
    script.propose(2, 1, Some(1));
    let decided = script.decide(2, 1, Some(item_id(8)));
    assert_eq!(decided, [SessionChange::PlanDecided(plan(2))]);

    let view = script.harness.session_view();
    let current = view.current_plan().unwrap();
    assert_eq!((current.id, current.version), (plan(2), 2));
    assert_eq!(
        (current.title.as_str(), current.body.as_str()),
        ("Plan 2", "1. Step of 2.")
    );
    let decision = current.decision.unwrap();
    assert_eq!(decision.by, Actor::Device(DEVICE_B));
    assert_eq!(
        decision.decision,
        PlanDecision::Accepted {
            start: PlanStart::Continue,
            item: item_id(8)
        }
    );

    script.harness.transport(TransportEvent::Closed);
    assert_eq!(script.harness.session_view().plans, view.plans, "offline");
    script.harness.advance(Duration::from_secs(60));
    let effects = script.harness.connect_ready();
    script.sub = script.harness.answer_session_subscribe(&effects);
    script.turn(2, Some(1), item_id(8), Some(plan(2)));
    assert_eq!(script.standing(2), Some(PlanStanding::Accepted));

    // A client that never saw the session gets the same from the replay alone.
    let mut fresh = Harness::ready();
    let sub = fresh.open_session();
    let events = script.sent.clone();
    fresh.push(sub, ServerBody::SessionEvents(SessionEvents { events }));
    assert_eq!(
        fresh.session_view().plans.all,
        script.harness.session_view().plans.all
    );
}

#[test]
fn a_chain_that_names_an_unknown_plan_fails_verification() {
    let broken: [fn(&mut Script); 4] = [
        |script| drop(script.propose(2, 1, Some(9))),
        |script| drop(script.propose(1, 1, None)),
        |script| drop(script.decide(9, 1, None)),
        |script| script.turn(2, Some(1), item_id(2), Some(plan(9))),
    ];
    for step in broken {
        let mut script = Script::new();
        script.turn(1, None, item_id(1), None);
        script.propose(1, 1, None);
        step(&mut script);
        assert!(matches!(
            script.harness.session_view().projection,
            ProjectionState::IntegrityFailed(failure)
                if failure.fault == IntegrityFault::InvalidProjection
        ));
    }
}

fn respond(answer: PlanAnswer) -> Mutation {
    Mutation::RespondPlan {
        session: qsession(),
        plan: plan(1),
        expected_leaf: turn(1),
        answer,
    }
}

#[test]
fn an_answer_is_sent_with_the_leaf_and_resent_with_its_key() {
    let mut harness = Harness::ready();
    let answer = PlanAnswer::Accept {
        start: PlanStart::Fresh,
        note: Some(String::from("skip step 3")),
    };
    let (id, effects) = harness.mutate(respond(answer));
    let is_plan = |body: &ClientBody| matches!(body, ClientBody::RespondPlan(_));
    let (_, ClientBody::RespondPlan(first)) = request(&effects, is_plan) else {
        panic!("matched above");
    };
    assert_eq!((first.plan_id, first.expected_leaf), (plan(1), turn(1)));
    assert_eq!(
        first.answer,
        PlanAnswerW::Accept {
            start: protocol::PlanStart::FRESH,
            note: Some(String::from("skip step 3")),
        }
    );
    let key = first.idempotency_key;

    harness.transport(TransportEvent::Closed);
    harness.advance(Duration::from_secs(60));
    let effects = harness.connect_ready();
    let (corr, ClientBody::RespondPlan(again)) = request(&effects, is_plan) else {
        panic!("matched above");
    };
    assert_eq!(again.idempotency_key, key);
    let effects = harness.reply(
        corr,
        ServerBody::PlanResponded(PlanResponded {
            plan_id: plan(1),
            decision: PlanDecisionW::Accepted {
                start: protocol::PlanStart::FRESH,
                item_id: item_id(8),
            },
            replayed: protocol::Replayed::Yes,
        }),
    );
    let [IntentStatus::Completed(IntentReply::PlanResponded(reply, Replayed::Yes))] =
        statuses(&effects, id).as_slice()
    else {
        panic!("typed reply");
    };
    assert_eq!(reply.plan, plan(1));
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn every_refusal_is_a_typed_failure_that_leaves_nothing_queued() {
    let cases = [
        (
            PreconditionCurrent::PlanDecided {
                outcome: protocol::PlanOutcome::REJECTED,
                by: Some(WireActor::Device(DEVICE_B)),
            },
            PlanRefusal::Decided {
                outcome: PlanOutcome::Rejected,
                by: Some(Actor::Device(DEVICE_B)),
            },
        ),
        (PreconditionCurrent::PlanSuperseded, PlanRefusal::Superseded),
        (PreconditionCurrent::LeafMoved, PlanRefusal::LeafMoved),
        (PreconditionCurrent::TurnRunning, PlanRefusal::TurnRunning),
        (PreconditionCurrent::LaneNotEmpty, PlanRefusal::LaneNotEmpty),
    ];
    for (current, refusal) in cases {
        let mut harness = Harness::ready();
        let (id, effects) = harness.mutate(respond(PlanAnswer::Reject));
        let (corr, _) = request(&effects, |body| matches!(body, ClientBody::RespondPlan(_)));
        let effects = harness.reply(corr, precondition(&current));
        assert_eq!(
            statuses(&effects, id),
            [&IntentStatus::Failed(IntentFailure::PlanRefused(refusal))]
        );
        assert!(harness.state.outbox(master()).is_empty());
    }
}
