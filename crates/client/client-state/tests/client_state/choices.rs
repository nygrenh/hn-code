//! The question which model writes a summary: its events, what each answer means, and answers.

use std::time::Duration;

use event_records::{
    Actor as RecordActor, ChoiceEvidence as RecordEvidence, ChoiceModel, ChoiceOutcome, ExtList,
    SummaryChoiceAsked, SummaryChoiceResolved, WithdrawnReason as RecordReason,
};
use hn_code_client_state::{
    TransportEvent,
    view::{
        Actor, ChoiceEnd, ChoiceEvidence, ChoiceStanding, ChoiceWork, ClientEvent, CostView,
        IntegrityFault, Intent, IntentFailure, IntentReply, IntentStatus, ModelUnusable, Mutation,
        ProjectionState, ReadRequest, Replayed, SessionChange, SessionStatus, SummaryCost,
        SummaryMethod, SummaryWriter, WithdrawnReason, WriterOutlook,
    },
};
use id_base::{ProfileId, ServerAddress, SummaryChoiceId, TurnId};
use protocol::{
    Archived, Availability, ChoiceEvidenceCode, ChoiceModelW, ChoiceWorkCode, ClientBody,
    ModelUnusableCode, PreconditionCurrent, ServerBody, SessionEvents, SessionFlags,
    SessionStatusPush, SubId, SummaryChoiceInfo, SummaryChoiceResponded, SummaryChoiceStateW,
    SummaryCostW, SummaryForecastW, SummaryMethodCode, SummaryWriterCode, WireActor, WireEvent,
    WithdrawnReasonCode, WriterOutlookW,
};

use crate::common::{
    Chain, Harness, SESSION, events, master, qsession, session_changes, statuses, turn_started,
};
use crate::fixtures::{item_id, precondition, request};
use crate::tool_events::DEVICE_B;

const TURN: TurnId = TurnId::from_bytes([50; 16]);

const fn choice(byte: u8) -> SummaryChoiceId {
    SummaryChoiceId::from_bytes([byte; 16])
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
        let turn = script.chain.event(turn_started(TURN, None, None));
        script.send(turn);
        script
    }

    fn send(&mut self, event: WireEvent) -> Vec<SessionChange> {
        self.sent.push(event.clone());
        let events = vec![event];
        let effects = self.harness.push(
            self.sub,
            ServerBody::SessionEvents(SessionEvents { events }),
        );
        session_changes(&effects).into_iter().cloned().collect()
    }

    fn ask(&mut self, id: u8, leaf: TurnId) -> Vec<SessionChange> {
        let model = |byte, name: &str| ChoiceModel {
            profile_id: ProfileId::from_bytes([byte; 16]),
            provider_kind: "openrouter".try_into().unwrap(),
            model: name.try_into().unwrap(),
        };
        let event = self.chain.event(
            SummaryChoiceAsked {
                choice_id: choice(id),
                item_id: item_id(id),
                leaf_turn_id: leaf,
                base_root_id: None,
                old: model(1, "large"),
                new: model(2, "small"),
                conversation_tokens: 210_000,
                limit_tokens: 28_000,
                evidence: RecordEvidence::Estimated,
                ext: ExtList::empty(),
            }
            .into(),
        );
        self.send(event)
    }

    fn resolve(&mut self, id: u8, outcome: ChoiceOutcome) -> Vec<SessionChange> {
        let actor = match outcome {
            ChoiceOutcome::Withdrawn(_) => RecordActor::Master,
            ChoiceOutcome::Old | ChoiceOutcome::New => RecordActor::Device(DEVICE_B),
        };
        let body = SummaryChoiceResolved {
            choice_id: choice(id),
            outcome,
            ext: ExtList::empty(),
        };
        let event = self.chain.event_by(body.into(), actor);
        self.send(event)
    }

    fn status(&mut self, open: Option<u8>) {
        let push = SessionStatusPush {
            status: if open.is_some() {
                protocol::SessionStatus::AWAITING_CHOICE
            } else {
                protocol::SessionStatus::IDLE
            },
            pending_approvals: 0,
            oldest_approval: None,
            waiting_plan: None,
            open_choice: open.map(choice),
            flags: SessionFlags {
                archived: Archived::No,
                unavailable: Availability::Ok,
            },
            head_seq: self.harness.session_view().head_seq,
        };
        self.harness
            .push(self.sub, ServerBody::SessionStatusPush(push));
    }

    fn end(&self, id: u8) -> Option<ChoiceEnd> {
        let view = self.harness.session_view();
        view.choices.get(choice(id))?.ended.map(|it| it.end)
    }
}

#[test]
fn a_question_and_its_end_survive_a_reconnect_and_a_new_client() {
    let mut script = Script::new();
    // The status may come before the event; it alone says that a question waits.
    script.status(Some(1));
    let view = script.harness.session_view();
    assert_eq!(view.status, SessionStatus::AwaitingChoice);
    assert_eq!(view.choices.waiting, Some(choice(1)));
    assert!(view.choices.open().is_none());

    let change = [SessionChange::SummaryChoice(choice(1))];
    assert_eq!(script.ask(1, TURN), change);
    let view = script.harness.session_view();
    let question = &view.choices.open().unwrap().question;
    assert_eq!((question.item, question.leaf), (item_id(1), TURN));
    assert_eq!(
        (question.conversation_tokens, question.limit_tokens),
        (210_000, 28_000)
    );
    assert_eq!(question.evidence, ChoiceEvidence::Estimated);
    let name = |writer| question.model(writer).map(|model| model.model.as_str());
    assert_eq!(name(SummaryWriter::Old), Some("large"));
    assert_eq!(name(SummaryWriter::New), Some("small"));
    assert_eq!(name(SummaryWriter::Unknown(9)), None);

    script.harness.transport(TransportEvent::Closed);
    assert_eq!(script.harness.session_view().choices.all, view.choices.all);
    script.harness.advance(Duration::from_secs(60));
    let effects = script.harness.connect_ready();
    script.sub = script.harness.answer_session_subscribe(&effects);

    assert_eq!(script.resolve(1, ChoiceOutcome::Old), change);
    script.status(None);
    let by = Actor::Device(DEVICE_B);
    let answered = ChoiceEnd::Answered {
        writer: SummaryWriter::Old,
        by,
    };
    assert_eq!(script.end(1), Some(answered));
    let view = script.harness.session_view();
    assert!(view.choices.open().is_none() && view.choices.waiting.is_none());

    script.ask(2, TURN);
    script.resolve(2, ChoiceOutcome::Withdrawn(RecordReason::FitsNow));
    let withdrawn = ChoiceEnd::Withdrawn(WithdrawnReason::FitsNow);
    assert_eq!(script.end(2), Some(withdrawn));

    // A client that never saw the session gets the same from the replay alone.
    let mut fresh = Harness::ready();
    let sub = fresh.open_session();
    let events = script.sent.clone();
    fresh.push(sub, ServerBody::SessionEvents(SessionEvents { events }));
    assert_eq!(
        fresh.session_view().choices,
        script.harness.session_view().choices
    );
}

#[test]
fn a_chain_with_a_question_out_of_place_fails_verification() {
    let broken: [fn(&mut Script); 5] = [
        |script| drop(script.ask(2, TURN)),
        |script| drop(script.resolve(9, ChoiceOutcome::New)),
        |script| {
            script.resolve(1, ChoiceOutcome::New);
            script.resolve(1, ChoiceOutcome::Old);
        },
        |script| {
            script.resolve(1, ChoiceOutcome::New);
            script.ask(1, TURN);
        },
        |script| {
            script.resolve(1, ChoiceOutcome::New);
            script.ask(2, TurnId::from_bytes([9; 16]));
        },
    ];
    for step in broken {
        let mut script = Script::new();
        script.ask(1, TURN);
        step(&mut script);
        assert!(matches!(
            script.harness.session_view().projection,
            ProjectionState::IntegrityFailed(failure)
                if failure.fault == IntegrityFault::InvalidProjection
        ));
    }
}

fn respond(writer: SummaryWriter) -> Mutation {
    Mutation::RespondSummaryChoice {
        session: qsession(),
        choice: choice(1),
        writer,
    }
}

const fn is_answer(body: &ClientBody) -> bool {
    matches!(body, ClientBody::RespondSummaryChoice(_))
}

#[test]
fn an_answer_is_resent_with_its_key() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.mutate(respond(SummaryWriter::New));
    let (_, ClientBody::RespondSummaryChoice(first)) = request(&effects, is_answer) else {
        panic!("matched above");
    };
    assert_eq!(
        (first.session_id, first.choice_id, first.writer),
        (SESSION, choice(1), SummaryWriterCode::NEW)
    );
    let key = first.idempotency_key;

    harness.transport(TransportEvent::Closed);
    harness.advance(Duration::from_secs(60));
    let effects = harness.connect_ready();
    let (corr, ClientBody::RespondSummaryChoice(again)) = request(&effects, is_answer) else {
        panic!("matched above");
    };
    assert_eq!(again.idempotency_key, key);
    let reply = SummaryChoiceResponded {
        choice_id: choice(1),
        writer: SummaryWriterCode::NEW,
        replayed: protocol::Replayed::Yes,
    };
    let effects = harness.reply(corr, ServerBody::SummaryChoiceResponded(reply));
    let [IntentStatus::Completed(IntentReply::ChoiceResponded(reply, Replayed::Yes))] =
        statuses(&effects, id).as_slice()
    else {
        panic!("typed reply");
    };
    assert_eq!(
        (reply.choice, reply.writer),
        (choice(1), SummaryWriter::New)
    );
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn a_late_answer_fails_with_the_earlier_end_and_leaves_nothing_queued() {
    let cases = [
        (
            PreconditionCurrent::SummaryChoiceAnswered {
                writer: SummaryWriterCode::OLD,
                by: WireActor::Device(DEVICE_B),
            },
            ChoiceEnd::Answered {
                writer: SummaryWriter::Old,
                by: Actor::Device(DEVICE_B),
            },
        ),
        (
            PreconditionCurrent::SummaryChoiceWithdrawn(WithdrawnReasonCode::MODEL_CHANGED),
            ChoiceEnd::Withdrawn(WithdrawnReason::ModelChanged),
        ),
        (
            PreconditionCurrent::SummaryChoiceWithdrawn(WithdrawnReasonCode::new(9)),
            ChoiceEnd::Withdrawn(WithdrawnReason::Unknown(9)),
        ),
    ];
    for (current, end) in cases {
        let mut harness = Harness::ready();
        let (id, effects) = harness.mutate(respond(SummaryWriter::New));
        let (corr, _) = request(&effects, is_answer);
        let effects = harness.reply(corr, precondition(&current));
        assert_eq!(
            statuses(&effects, id),
            [&IntentStatus::Failed(IntentFailure::ChoiceClosed(end))]
        );
        assert!(harness.state.outbox(master()).is_empty());
    }
}

fn info(id: u8, state: SummaryChoiceStateW) -> ServerBody {
    let model = |byte, name: &str| ChoiceModelW {
        profile_id: ProfileId::from_bytes([byte; 16]),
        provider_kind: String::from("openrouter"),
        model: name.to_owned(),
    };
    ServerBody::SummaryChoiceInfo(SummaryChoiceInfo {
        choice_id: choice(id),
        item_id: item_id(1),
        leaf_turn_id: TURN,
        old: model(1, "large"),
        new: model(2, "small"),
        conversation_tokens: 210_000,
        limit_tokens: 28_000,
        evidence: ChoiceEvidenceCode::REFUSED,
        state,
    })
}

fn read(harness: &mut Harness, reply: ServerBody) -> Vec<hn_code_client_state::Effect> {
    let (_, effects) = harness.intent(Intent::Read(ReadRequest::ReadSummaryChoice {
        session: qsession(),
        choice: choice(1),
    }));
    let is_read = |body: &ClientBody| matches!(body, ClientBody::ReadSummaryChoice(_));
    let (corr, _) = request(&effects, is_read);
    harness.reply(corr, reply)
}

fn standing(state: SummaryChoiceStateW) -> ChoiceStanding {
    let mut harness = Harness::ready();
    let effects = read(&mut harness, info(1, state));
    let mut replies = events(&effects)
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::Intent {
                status: IntentStatus::Completed(IntentReply::SummaryChoice(view)),
                ..
            } => Some(view),
            _ => None,
        });
    let view = replies.next().expect("a typed reply");
    assert_eq!(view.question.evidence, ChoiceEvidence::Refused);
    view.standing.clone()
}

#[test]
fn a_read_tells_what_each_answer_means_now() {
    let server = ServerAddress::of_url("http://localhost:8080").unwrap();
    let forecast = |cost| SummaryForecastW {
        method: SummaryMethodCode::TRANSCRIPT,
        requests: 9,
        input_tokens: 240_000,
        output_tokens: 40_000,
        cost,
    };
    let open = standing(SummaryChoiceStateW::Open {
        work: ChoiceWorkCode::SUMMARY,
        old: WriterOutlookW::Ready {
            server: server.clone(),
            forecast: forecast(SummaryCostW::UpTo(630)),
        },
        new: WriterOutlookW::TooLong {
            server: server.clone(),
        },
    });
    let ChoiceStanding::Open {
        work: ChoiceWork::Summary,
        old: WriterOutlook::Ready {
            server: at,
            forecast,
        },
        new: WriterOutlook::TooLong { .. },
    } = open
    else {
        panic!("open, not {open:?}");
    };
    assert_eq!(at, server);
    assert_eq!(
        (forecast.method, forecast.requests),
        (SummaryMethod::Transcript, 9)
    );
    assert_eq!(forecast.cost, SummaryCost::UpTo(CostView::from_pico(630)));

    let reasons = [
        (
            ModelUnusableCode::PROFILE_REMOVED,
            None,
            ModelUnusable::ProfileRemoved,
        ),
        (
            ModelUnusableCode::SECRET_MISSING,
            None,
            ModelUnusable::SecretMissing,
        ),
        (
            ModelUnusableCode::OTHER_MODEL,
            Some("other"),
            ModelUnusable::OtherModel(String::from("other")),
        ),
        (
            ModelUnusableCode::new(9),
            None,
            ModelUnusable::InvalidProfile,
        ),
    ];
    for (reason, model, expected) in reasons {
        let old = WriterOutlookW::Unusable {
            reason,
            model: model.map(str::to_owned),
        };
        let new = WriterOutlookW::TooLong {
            server: server.clone(),
        };
        let ChoiceStanding::Open { old, .. } = standing(SummaryChoiceStateW::Open {
            work: ChoiceWorkCode::MESSAGE,
            old,
            new,
        }) else {
            panic!("open");
        };
        assert_eq!(old, WriterOutlook::Unusable(expected));
    }

    let closed = standing(SummaryChoiceStateW::Withdrawn {
        reason: WithdrawnReasonCode::MESSAGE_GONE,
    });
    let gone = ChoiceEnd::Withdrawn(WithdrawnReason::MessageGone);
    assert_eq!(closed, ChoiceStanding::Closed(gone));
}

#[test]
fn a_reply_about_another_question_is_malformed() {
    let mut harness = Harness::ready();
    let state = SummaryChoiceStateW::Withdrawn {
        reason: WithdrawnReasonCode::FITS_NOW,
    };
    let effects = read(&mut harness, info(2, state));
    assert!(events(&effects).into_iter().any(|event| matches!(
        event,
        ClientEvent::Intent {
            status: IntentStatus::Failed(IntentFailure::MalformedResponse),
            ..
        }
    )));
}
