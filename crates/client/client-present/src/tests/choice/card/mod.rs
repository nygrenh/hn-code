//! The question as clients show it: what each answer says, and every state on the way.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{DeviceId, ProfileId, ServerAddress, SummaryChoiceId};
use client_state::view::{
    ActionOutcome, Actor, ChoiceEnd, ChoiceEvidence, ChoiceStanding, ChoiceView, ChoiceWork,
    CostView, EndedChoice, Fetch, IntentFailure, IntentId, IntentReply, ItemKind, ItemState,
    LaneKind, Mode, ModelUnusable, Mutation, MutationKind, PendingState, PendingView, Q,
    QueueEntry, QueueItemRow, QueueLane, QueueView, ReadRequest, Remote, RemoteSource, RpcCode,
    RpcFailure, RpcFailureDetail, SessionView, SummaryChoiceView, SummaryCost, SummaryForecast,
    SummaryMethod, SummaryWriter, SyncState, Target, TurnOverrides, WithdrawnReason, WorkItemView,
    WriterOutlook,
};
use time_base::Timestamp;

use super::super::plan::view;
use super::question;
use crate::{
    ActionNews, ChoiceCard, ChoiceStep, ChoiceWatch, choice_answer, choice_card, use_profile,
};

fn ready(url: &str, method: SummaryMethod, requests: u16, cost: SummaryCost) -> WriterOutlook {
    WriterOutlook::Ready {
        server: ServerAddress::of_url(url).expect("a valid address"),
        forecast: SummaryForecast {
            method,
            requests,
            input_tokens: 210_000,
            output_tokens: 4_000,
            cost,
        },
    }
}

fn up_to(pico: u64) -> SummaryCost {
    SummaryCost::UpTo(CostView::from_pico(pico))
}

fn old() -> WriterOutlook {
    let url = "https://openrouter.ai/api/v1";
    ready(url, SummaryMethod::Whole, 1, up_to(630_000_000_000))
}

fn new() -> WriterOutlook {
    ready(
        "http://localhost:8080",
        SummaryMethod::Transcript,
        9,
        SummaryCost::NoCharge,
    )
}

fn open() -> IntentReply {
    standing(ChoiceStanding::Open {
        work: ChoiceWork::Summary,
        old: old(),
        new: new(),
    })
}

fn standing(standing: ChoiceStanding) -> IntentReply {
    IntentReply::SummaryChoice(Box::new(SummaryChoiceView {
        question: question(),
        standing,
    }))
}

fn read(value: Option<IntentReply>, fetch: Fetch) -> Remote<Arc<IntentReply>> {
    Remote {
        value: value.map(Arc::new),
        fetch,
        source: RemoteSource::Live,
    }
}

/// A live session whose status says that the question waits; its event is on the way.
fn waiting() -> SessionView {
    let mut view = view(Vec::new(), Vec::new());
    view.choices.waiting = Some(question().id);
    view
}

fn asked(ended: Option<ChoiceEnd>) -> Arc<ChoiceView> {
    let at = Timestamp::from_unix_millis(0).expect("the epoch");
    Arc::new(ChoiceView {
        question: question(),
        asked_at: at,
        ended: ended.map(|end| EndedChoice { end, at }),
    })
}

fn card(view: &SessionView, held: &Remote<Arc<IntentReply>>) -> Option<ChoiceCard> {
    choice_card(view, None, |_| held.clone(), |_| ActionNews::default())
}

#[test]
fn each_answer_says_where_it_sends_what_and_the_most_it_costs() {
    let question = question();
    let cheap = ready("https://a.example", SummaryMethod::ToAnchor, 1, up_to(0));
    let cases = [
        (
            SummaryWriter::Old,
            old(),
            vec![
                "Sends about 210k tokens to openrouter.ai.",
                "Costs up to about $0.63, less if the provider still has it cached.",
                "Reads everything at once.",
            ],
        ),
        (
            SummaryWriter::New,
            new(),
            vec![
                "Sends the conversation in about 9 parts to localhost:8080, about 210k tokens in all.",
                "There is no provider charge.",
                "Long results are shortened, so details may be lost.",
            ],
        ),
        (
            SummaryWriter::New,
            cheap,
            vec![
                "Sends about 210k tokens to a.example.",
                "Costs nothing by the listed price.",
                "Reads all of it up to the newest messages, which the new model gets word for word.",
            ],
        ),
    ];
    for (writer, outlook, expected) in cases {
        let answer = choice_answer(&question, writer, &outlook);
        assert_eq!(answer.lines, expected);
        assert!(answer.usable);
    }
    let labels = [SummaryWriter::Old, SummaryWriter::New]
        .map(|writer| choice_answer(&question, writer, &old()).label);
    assert_eq!(labels, ["large (previous model)", "small (new model)"]);
}

#[test]
fn a_model_that_cannot_write_it_says_why_and_cannot_be_chosen() {
    let server = ServerAddress::of_url("http://localhost:8080").expect("a valid address");
    let unusable = WriterOutlook::Unusable;
    let cases = [
        (
            WriterOutlook::TooLong { server },
            "large cannot write it: the conversation is too long for it, even in parts.",
        ),
        (
            unusable(ModelUnusable::ProfileRemoved),
            "large cannot be used: its profile was removed.",
        ),
        (
            unusable(ModelUnusable::SecretMissing),
            "large cannot be used: its API key is missing.",
        ),
        (
            unusable(ModelUnusable::OtherModel(String::from("huge"))),
            "large cannot be used: its profile now uses huge.",
        ),
        (
            unusable(ModelUnusable::InvalidProfile),
            "large cannot be used: the settings of its profile do not work.",
        ),
    ];
    for (old, expected) in cases {
        let reply = standing(ChoiceStanding::Open {
            work: ChoiceWork::Message,
            old,
            new: new(),
        });
        let card = card(&waiting(), &read(Some(reply), Fetch::Idle)).expect("it waits");
        let first = card.answers().first().expect("both are shown");
        assert_eq!(first.lines, [expected]);
        assert!(card.usable(SummaryWriter::Old).is_none());
        assert!(card.usable(SummaryWriter::New).is_some());
        assert!(card.rereadable() && card.removable());
    }
}

#[test]
fn the_size_does_not_claim_a_limit_that_was_refused() {
    let mut question = question();
    let size = crate::choice_size(&question);
    let expected = "It is about 210k tokens. This model can read 28k. It must be summarised first.";
    assert_eq!(size, expected);
    question.evidence = ChoiceEvidence::Refused;
    question.limit_tokens = 400_000;
    let size = crate::choice_size(&question);
    assert!(size.contains("should read 400k, but refused it"), "{size}");
}

#[test]
fn the_question_is_known_from_the_read_before_its_event_arrives() {
    let mut view = waiting();
    let before = card(&view, &read(None, Fetch::InFlight)).expect("it waits");
    assert_eq!(before.step, ChoiceStep::Reading);
    assert_eq!(before.title(), "Waiting for your choice");
    assert!(!before.removable(), "the request is not known yet");

    let held = read(Some(open()), Fetch::Idle);
    let known = card(&view, &held).expect("it waits");
    assert_eq!(known.title(), "This conversation does not fit small");
    assert_eq!(known.answers().len(), 2);
    view.choices.all = vec![asked(None)];
    assert_eq!(card(&view, &held).expect("it waits"), known);
}

#[test]
fn a_read_about_an_older_question_is_not_shown() {
    let mut view = waiting();
    view.choices.waiting = Some(SummaryChoiceId::from_bytes([9; 16]));
    let card = card(&view, &read(Some(open()), Fetch::Idle)).expect("it waits");
    assert_eq!(card.step, ChoiceStep::Reading);
    assert_eq!(card.question, None);
}

#[test]
fn an_end_is_shown_by_whatever_tells_it_first() {
    let by = Actor::Device(DeviceId::from_bytes([9; 32]));
    let answered = ChoiceEnd::Answered {
        writer: SummaryWriter::Old,
        by,
    };
    let mut view = waiting();
    let held = read(
        Some(standing(ChoiceStanding::Closed(answered))),
        Fetch::Idle,
    );
    let closed = card(&view, &held).expect("the session still says it waits");
    assert_eq!(closed.step, ChoiceStep::Ended(answered));
    assert_eq!(
        closed.state(Some("Laptop")).as_deref(),
        Some("Already answered on Laptop: large writes the summary")
    );
    // The event ends it for good, also when the status is behind.
    let withdrawn = ChoiceEnd::Withdrawn(WithdrawnReason::MessageGone);
    view.choices.all = vec![asked(Some(withdrawn))];
    assert_eq!(card(&view, &held), None);
}

#[test]
fn an_answer_on_its_way_hides_the_buttons_until_it_is_settled() {
    let view = waiting();
    let held = read(Some(open()), Fetch::Idle);
    let step = |pending: Option<PendingState>, result: Option<Result<(), IntentFailure>>| {
        let intent = IntentId::new(1);
        let kind = MutationKind::RespondSummaryChoice;
        let pending = pending.map(|state| PendingView {
            intent,
            kind,
            state,
        });
        let outcome = result.map(|result| ActionOutcome {
            intent,
            kind,
            result,
        });
        let news = |target| match target {
            Target::SummaryChoice(_) => ActionNews {
                pending: pending.as_ref(),
                outcome: outcome.as_ref(),
            },
            _ => ActionNews::default(),
        };
        choice_card(&view, None, |_| held.clone(), news).expect("it waits")
    };
    let state = |card: ChoiceCard| card.state(None).unwrap_or_default();
    let sending = step(Some(PendingState::InFlight), None);
    assert!(sending.answers().is_empty() && !sending.removable());
    assert_eq!(state(sending), "Sending your answer");
    // The connection dropped after it was sent.
    let unsure = step(Some(PendingState::Uncertain), None);
    assert_eq!(state(unsure), "Waiting for confirmation");
    // The master took it; its event is still to come.
    assert_eq!(state(step(None, Some(Ok(())))), "Answer received");
    let end = ChoiceEnd::Withdrawn(WithdrawnReason::FitsNow);
    let late = step(None, Some(Err(IntentFailure::ChoiceClosed(end))));
    assert_eq!(late.problem, None);
    assert_eq!(state(late), "The conversation fits the new model now");
    // Nothing was recorded, so it can be answered again.
    let failed = step(None, Some(Err(IntentFailure::Timeout)));
    assert!(failed.problem.is_some());
    assert_eq!(failed.answers().len(), 2);
}

#[test]
fn removing_the_request_is_followed_like_an_answer() {
    let view = waiting();
    let held = read(Some(open()), Fetch::Idle);
    let step = |kind, result: Result<(), IntentFailure>| {
        let outcome = ActionOutcome {
            intent: IntentId::new(1),
            kind,
            result,
        };
        let news = |target| match target {
            Target::Queue(item) if *item.id() == question().item => ActionNews {
                pending: None,
                outcome: Some(&outcome),
            },
            _ => ActionNews::default(),
        };
        choice_card(&view, None, |_| held.clone(), news)
            .expect("it waits")
            .step
    };
    let removed = step(MutationKind::CancelQueueItem, Ok(()));
    assert_eq!(removed, ChoiceStep::Taken("Request removed"));
    // An edit of what waits keeps the question.
    let edited = step(MutationKind::ReplaceQueueItem, Ok(()));
    assert!(matches!(edited, ChoiceStep::Ask(_)));
}

#[test]
fn a_message_can_go_to_the_previous_model_instead() {
    let view = waiting();
    let of = |work, old| {
        let reply = standing(ChoiceStanding::Open {
            work,
            old,
            new: new(),
        });
        card(&view, &read(Some(reply), Fetch::Idle)).expect("it waits")
    };
    let message = of(ChoiceWork::Message, old());
    let instead = message.old_model_instead().expect("the old model works");
    assert_eq!(instead.0, question().old.profile);
    let label = format!("Use {} for this message instead", question().old.model);
    assert_eq!(instead.1, label);
    assert_eq!(
        message.unsent(),
        "Your message is waiting and has not been sent."
    );
    assert_eq!(message.remove_label(), "Remove the message");

    // It may still answer when the summary itself is too long for it.
    let server = ServerAddress::of_url("https://a.example").expect("a valid address");
    let long = of(ChoiceWork::Message, WriterOutlook::TooLong { server });
    assert!(long.old_model_instead().is_some());
    let gone = WriterOutlook::Unusable(ModelUnusable::ProfileRemoved);
    let gone = of(ChoiceWork::Message, gone);
    assert_eq!(gone.old_model_instead(), None);
    // A request for a summary has no message to send.
    let request = of(ChoiceWork::Summary, old());
    assert_eq!(request.old_model_instead(), None);
    assert_eq!(request.remove_label(), "Remove the request");

    let news = PendingView {
        intent: IntentId::new(1),
        kind: MutationKind::SetQueueItemOptions,
        state: PendingState::InFlight,
    };
    let sending = choice_card(
        &view,
        None,
        |_| read(Some(open()), Fetch::Idle),
        |target| match target {
            Target::Queue(_) => ActionNews {
                pending: Some(&news),
                outcome: None,
            },
            _ => ActionNews::default(),
        },
    );
    let step = sending.expect("it waits").step;
    assert_eq!(step, ChoiceStep::Sending("Changing the message"));
}

/// The queue with the waiting message, which goes to `profile`.
fn queue(profile: Option<ProfileId>) -> QueueView {
    let session = waiting().session;
    let at = Timestamp::from_unix_millis(0).expect("the epoch");
    let message = WorkItemView {
        id: Q::new(session.master(), question().item),
        lane: LaneKind::Turn,
        lane_key: None,
        kind: ItemKind::Turn,
        position: 0,
        state: ItemState::Queued,
        failure_class: None,
        effects: None,
        outcome_message: None,
        ended_by: None,
        revision: 7,
        delivery: None,
        overrides: Some(TurnOverrides {
            profile,
            mode: Some(Mode::Ask),
        }),
        preview: String::from("and now?"),
        turn: None,
        retry_of: None,
        submitted_by: Actor::Master,
        submitted_at: at,
        last_edited_by: None,
        updated_at: at,
    };
    QueueView {
        session,
        loaded: true,
        sync: SyncState::Live,
        change_seq: 1,
        lanes: vec![QueueLane {
            kind: LaneKind::Turn,
            key: None,
            entries: vec![QueueEntry::Item(Box::new(QueueItemRow {
                item: message,
                pending: Vec::new(),
                conflicts: Vec::new(),
            }))],
        }],
    }
}

/// An action on the waiting message that ended with `result`.
fn ended(kind: MutationKind, result: Result<(), IntentFailure>) -> ActionOutcome {
    ActionOutcome {
        intent: IntentId::new(1),
        kind,
        result,
    }
}

fn about_message<'a>(outcome: &'a ActionOutcome) -> impl Fn(Target) -> ActionNews<'a> {
    move |target| ActionNews {
        pending: None,
        outcome: matches!(target, Target::Queue(_)).then_some(outcome),
    }
}

#[test]
fn only_the_model_of_the_message_changes() {
    let queue = queue(None);
    let row = queue.row(question().item).expect("it waits");
    let old = question().old.profile;
    let change = use_profile(queue.session, &row.item, old);
    let wanted = Mutation::SetQueueItemOptions {
        session: queue.session,
        item: question().item,
        expected_revision: 7,
        delivery: None,
        overrides: Some(TurnOverrides {
            profile: Some(old),
            mode: Some(Mode::Ask),
        }),
    };
    assert_eq!(change, wanted);
}

#[test]
fn after_the_change_was_taken_the_question_does_not_come_back() {
    let view = waiting();
    let old = question().old.profile;
    let held = read(Some(open()), Fetch::Idle);
    let step = |queue: &QueueView, outcome: &ActionOutcome| {
        let card = choice_card(&view, Some(queue), |_| held.clone(), about_message(outcome));
        card.expect("the event is still to come")
    };
    let kind = MutationKind::SetQueueItemOptions;
    let taken = step(&queue(Some(old)), &ended(kind, Ok(())));
    assert_eq!(
        taken.state(None).as_deref(),
        Some("The previous model answers this message")
    );
    assert!(taken.answers().is_empty() && !taken.removable());
    // Another change of the message, such as its place, leaves the question open.
    let other = step(&queue(None), &ended(kind, Ok(())));
    assert_eq!(other.answers().len(), 2);
    // A refused one says why.
    let failed = step(&queue(None), &ended(kind, Err(IntentFailure::Timeout)));
    assert!(failed.problem.is_some());
    assert_eq!(failed.answers().len(), 2);
}

#[test]
fn a_change_that_lost_against_a_newer_one_can_be_made_again() {
    let view = waiting();
    let failure = RpcFailure {
        code: RpcCode::PreconditionFailed,
        message: String::new(),
        detail: RpcFailureDetail::None,
        retry_after_ms: None,
    };
    let pending = PendingView {
        intent: IntentId::new(1),
        kind: MutationKind::SetQueueItemOptions,
        state: PendingState::Conflict(failure),
    };
    let news = |target| ActionNews {
        pending: matches!(target, Target::Queue(_)).then_some(&pending),
        outcome: None,
    };
    let held = read(Some(open()), Fetch::Idle);
    let card = choice_card(&view, Some(&queue(None)), |_| held.clone(), news).expect("it waits");
    assert_eq!(card.answers().len(), 2);
    let problem = card.problem.expect("a reason");
    assert_eq!(problem.headline, "The change conflicts with a newer one");
}

#[test]
fn an_own_change_of_the_model_is_not_told_as_news() {
    let old = question().old.profile;
    let held = |_: &ReadRequest| read(Some(open()), Fetch::Idle);
    let told = |queue: &QueueView, outcome: &ActionOutcome, reason| {
        let mut view = waiting();
        view.choices.all = vec![asked(None)];
        let mut watch = ChoiceWatch::default();
        watch.next(&view, held);
        view.choices.all = vec![asked(Some(ChoiceEnd::Withdrawn(reason)))];
        let news = about_message(outcome);
        watch.ended(&view, None, Some(queue), news).is_some()
    };
    let done = ended(MutationKind::SetQueueItemOptions, Ok(()));
    let changed = WithdrawnReason::ModelChanged;
    assert!(!told(&queue(Some(old)), &done, changed));
    // It ended for something else, or by the change of another client.
    assert!(told(&queue(Some(old)), &done, WithdrawnReason::FitsNow));
    assert!(told(&queue(None), &done, changed));
    let none = ended(MutationKind::ReplaceQueueItem, Ok(()));
    assert!(told(&queue(Some(old)), &none, changed));
}

#[test]
fn a_question_is_read_once_and_again_after_a_reconnect() {
    let mut watch = ChoiceWatch::default();
    let mut view = waiting();
    let nothing = |_: &ReadRequest| Remote::default();
    let held = |_: &ReadRequest| read(Some(open()), Fetch::Idle);
    let flying = |_: &ReadRequest| read(None, Fetch::InFlight);
    let wanted = ReadRequest::ReadSummaryChoice {
        session: view.session,
        choice: question().id,
    };

    view.sync = SyncState::CatchingUp;
    assert_eq!(watch.next(&view, nothing), None);
    view.sync = SyncState::Live;
    assert_eq!(watch.next(&view, nothing), Some(wanted.clone()));
    // Not twice while the first is still on its way to the snapshot.
    assert_eq!(watch.next(&view, nothing), None);
    assert_eq!(watch.next(&view, flying), None);
    assert_eq!(watch.next(&view, held), None);
    // A master that restarted may have other prices and keys.
    view.sync = SyncState::Detached;
    assert_eq!(watch.next(&view, held), None);
    view.sync = SyncState::Live;
    assert_eq!(watch.next(&view, held), Some(wanted.clone()));
    assert_eq!(watch.next(&view, held), None);
    // A profile changed.
    watch.again();
    assert_eq!(watch.next(&view, held), Some(wanted.clone()));
    assert_eq!(watch.next(&view, held), None);
    // The cache dropped it.
    assert_eq!(watch.next(&view, nothing), Some(wanted));
    // The next question is another one.
    let next = SummaryChoiceId::from_bytes([9; 16]);
    view.choices.waiting = Some(next);
    let read = watch.next(&view, nothing);
    assert!(matches!(read, Some(ReadRequest::ReadSummaryChoice { choice, .. }) if choice == next));
}

#[test]
fn an_end_from_elsewhere_is_told_once_and_an_own_one_not_again() {
    let own = DeviceId::from_bytes([1; 32]);
    let answered = |by| ChoiceEnd::Answered {
        writer: SummaryWriter::New,
        by: Actor::Device(by),
    };
    let held = |_: &ReadRequest| read(Some(open()), Fetch::Idle);
    let quiet = |_| ActionNews::default();
    let shown = || {
        let mut view = waiting();
        view.choices.all = vec![asked(None)];
        let mut watch = ChoiceWatch::default();
        watch.next(&view, held);
        assert_eq!(watch.ended(&view, Some(own), None, quiet), None);
        (view, watch)
    };

    let (mut view, mut watch) = shown();
    let end = answered(DeviceId::from_bytes([9; 32]));
    view.choices.waiting = None;
    view.choices.all = vec![asked(Some(end))];
    let told = watch.ended(&view, Some(own), None, quiet).expect("news");
    assert_eq!((told.end, told.question), (end, question()));
    assert_eq!(watch.ended(&view, Some(own), None, quiet), None);

    let (_, mut watch) = shown();
    view.choices.all = vec![asked(Some(answered(own)))];
    assert_eq!(watch.ended(&view, Some(own), None, quiet), None);

    // The refusal of this device's late answer already says who was first.
    let (_, mut watch) = shown();
    view.choices.all = vec![asked(Some(end))];
    let refused = ActionOutcome {
        intent: IntentId::new(1),
        kind: MutationKind::RespondSummaryChoice,
        result: Err(IntentFailure::ChoiceClosed(end)),
    };
    let news = |target| ActionNews {
        pending: None,
        outcome: matches!(target, Target::SummaryChoice(_)).then_some(&refused),
    };
    assert_eq!(watch.ended(&view, Some(own), None, news), None);
}

#[test]
fn an_old_question_is_not_asked_while_the_history_is_still_read() {
    let mut view = view(Vec::new(), Vec::new());
    view.choices.all = vec![asked(None)];
    view.sync = SyncState::CatchingUp;
    view.server_head_seq = 9;
    assert_eq!(crate::choice_open(&view), None);
    view.sync = SyncState::Live;
    assert_eq!(crate::choice_open(&view), Some(question().id));
}
