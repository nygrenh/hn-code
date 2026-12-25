//! The question which model writes a summary, in every state, wide and narrow in both themes.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::DeviceId;
use client_state::view::{
    ActionOutcome, Actor, ChoiceEnd, ChoiceStanding, ChoiceWork, IntentFailure, IntentId,
    IntentReply, ItemState, MutationKind, PendingState, PendingView, Q, ReadRequest,
    SummaryChoiceView, SummaryWriter, Target, TurnOverrides, WriterOutlook,
};

use crate::app::{App, Message};
use crate::demo::choice::{
    NO_KEY, REQUEST, asked, choice_id, hosted, local, question, read, read_for,
};
use crate::model::Model;
use crate::tests::live::queue::{entry, item, queue_view, show as show_queue};

use super::plans::{expect, expect_none, show, showing, texts};

const ANSWERS: [&str; 2] = ["openai/gpt-6 (previous model)", "qwen3-32b (new model)"];
const REMOVE: &str = "Remove the request";

fn with(change: impl FnOnce(&mut Model, ReadRequest)) -> App {
    let session = crate::demo::model().unwrap().newest().unwrap();
    let mut app = showing(asked(session, 1, None).unwrap());
    let mut model = (*app.model).clone();
    let choice = choice_id(1);
    change(
        &mut model,
        ReadRequest::ReadSummaryChoice { session, choice },
    );
    drop(app.update(Message::Snapshot(Arc::new(model))));
    app
}

fn answered(view: SummaryChoiceView) -> App {
    let reply = IntentReply::SummaryChoice(Box::new(view));
    with(|model, resource| model.set_read(resource, Ok(reply)))
}

fn open(old: WriterOutlook) -> App {
    answered(read(1, old, local().unwrap()))
}

#[test]
fn both_answers_say_where_the_conversation_goes_and_what_it_costs() {
    let mut app = open(hosted(Some(63)).unwrap());
    let seen = texts(&mut app, "choice");
    expect(&seen, &ANSWERS);
    expect(
        &seen,
        &[
            "This conversation does not fit qwen3-32b",
            "It is about 210k tokens. This model can read 28k. It must be summarised first.",
            "Which model should write the summary?",
            "Sends about 212k tokens to openrouter.ai.",
            "Costs up to about $0.63, less if the provider still has it cached.",
            "Sends the conversation in about 9 parts to localhost:8080",
            "Your request is waiting and has not been sent.",
            REMOVE,
        ],
    );
    expect_none(&seen, &["Check again"]);
}

#[test]
fn without_a_connection_nothing_can_be_pressed() {
    let mut app = open(hosted(Some(63)).unwrap());
    app.sink = None;
    app.input = iced::widget::text_editor::Content::with_text("half a thought");
    expect(&texts(&mut app, "choice-offline"), &ANSWERS);
}

#[test]
fn an_unknown_price_is_said() {
    let seen = texts(&mut open(hosted(None).unwrap()), "choice-unknown-price");
    expect(
        &seen,
        &["The price is not known.", "There is no provider charge."],
    );
}

#[test]
fn a_model_that_cannot_be_used_says_why_and_can_be_checked_again() {
    let seen = texts(&mut open(NO_KEY), "choice-one-unusable");
    expect(&seen, &ANSWERS);
    expect(
        &seen,
        &[
            "openai/gpt-6 cannot be used: its API key is missing.",
            "Check again",
        ],
    );
}

#[test]
fn reading_and_a_failed_read_offer_no_answer() {
    let seen = texts(&mut with(|_, _| {}), "choice-reading");
    expect(
        &seen,
        &[
            "Reading what each answer would send",
            "Remove it from the queue",
        ],
    );
    expect_none(&seen, &ANSWERS);
    let mut app = with(|model, resource| {
        model.set_read(resource, Err(IntentFailure::ConnectionLost));
    });
    let seen = texts(&mut app, "choice-unreadable");
    expect(
        &seen,
        &[
            "The answers could not be read",
            "Check again",
            "Remove it from the queue",
        ],
    );
    expect_none(&seen, &ANSWERS);
}

#[test]
fn an_answer_on_its_way_through_a_lost_connection_keeps_its_place() {
    for (state, words) in [
        (PendingState::InFlight, "Sending your answer"),
        (PendingState::Queued, "Answer waiting to send"),
        (PendingState::Uncertain, "Waiting for confirmation"),
    ] {
        let mut app = open(hosted(Some(63)).unwrap());
        let target = client_present::choice_target(app.active.unwrap(), choice_id(1));
        let pending = PendingView {
            intent: IntentId::new(1),
            kind: MutationKind::RespondSummaryChoice,
            state,
        };
        let model = Arc::make_mut(&mut app.model);
        model.test_pending.insert(target, pending);
        let seen = texts(&mut app, "choice-sending");
        expect(&seen, &[words]);
        expect_none(&seen, &ANSWERS);
        expect_none(&seen, &[REMOVE]);
    }
}

#[test]
fn a_failed_answer_says_why_and_can_be_given_again() {
    let mut app = open(hosted(Some(63)).unwrap());
    let target = client_present::choice_target(app.active.unwrap(), choice_id(1));
    let outcome = ActionOutcome {
        intent: IntentId::new(1),
        kind: MutationKind::RespondSummaryChoice,
        result: Err(IntentFailure::Timeout),
    };
    let model = Arc::make_mut(&mut app.model);
    model.test_outcomes.insert(target, outcome);
    let seen = texts(&mut app, "choice-failed");
    expect(&seen, &ANSWERS);
}

#[test]
fn an_answer_from_elsewhere_that_only_the_read_knows_is_shown() {
    let mut view = read(1, NO_KEY, NO_KEY);
    view.standing = ChoiceStanding::Closed(ChoiceEnd::Answered {
        writer: SummaryWriter::Old,
        by: Actor::Device(DeviceId::from_bytes([9; 32])),
    });
    let seen = texts(&mut answered(view), "choice-ended");
    let ended = "Already answered on another device: openai/gpt-6 writes the summary";
    expect(&seen, &[ended]);
    expect_none(&seen, &ANSWERS);
}

#[test]
fn the_message_field_comes_back_when_the_question_ends() {
    let mut app = open(hosted(Some(63)).unwrap());
    let session = app.active.unwrap();
    app.input = iced::widget::text_editor::Content::with_text("half a thought");
    let end = ChoiceEnd::Answered {
        writer: SummaryWriter::New,
        by: Actor::Device(DeviceId::from_bytes([9; 32])),
    };
    show(&mut app, asked(session, 1, Some(end)).unwrap());
    let seen = texts(&mut app, "choice-answered-elsewhere");
    expect_none(&seen, &ANSWERS);
    expect(
        &seen,
        &["Already answered on another device: qwen3-32b writes the summary"],
    );
    assert_eq!(app.input.text().trim(), "half a thought");
}

const INSTEAD: &str = "Use openai/gpt-6 for this message instead";

/// A message waits in the queue, for which `profile` was chosen if any.
fn message(old: WriterOutlook, profile: Option<client_state::re_exports::ProfileId>) -> App {
    let mut app = answered(read_for(ChoiceWork::Message, 1, old, local().unwrap()));
    let session = app.active.unwrap();
    let mut waits = item(session, 1, ItemState::Queued, 3);
    waits.id = Q::new(session.master(), REQUEST);
    waits.overrides = Some(TurnOverrides {
        profile,
        mode: None,
    });
    show_queue(&mut app, queue_view(session, vec![entry(waits)]));
    app
}

#[test]
fn a_message_can_go_to_the_previous_model_instead() {
    let seen = texts(
        &mut message(hosted(Some(63)).unwrap(), None),
        "choice-message",
    );
    expect(&seen, &ANSWERS);
    let wanted = "Your message is waiting and has not been sent.";
    expect(&seen, &[wanted, INSTEAD, "Remove the message"]);
    let seen = texts(&mut message(NO_KEY, None), "choice-message-unusable");
    expect_none(&seen, &[INSTEAD]);
    expect(&seen, &["Check again", "Remove the message"]);
    // A request for a summary has no message to give away.
    let seen = texts(&mut open(hosted(Some(63)).unwrap()), "choice");
    expect_none(&seen, &[INSTEAD]);
}

#[test]
fn a_taken_change_never_shows_the_question_again() {
    let old = question(1, client_state::re_exports::TurnId::from_bytes([1; 16])).old;
    let mut app = message(hosted(Some(63)).unwrap(), Some(old.profile));
    let target = Target::Queue(Q::new(app.active.unwrap().master(), REQUEST));
    let outcome = ActionOutcome {
        intent: IntentId::new(1),
        kind: MutationKind::SetQueueItemOptions,
        result: Ok(()),
    };
    let model = Arc::make_mut(&mut app.model);
    model.test_outcomes.insert(target, outcome);
    let seen = texts(&mut app, "choice-changed");
    expect(&seen, &["The previous model answers this message"]);
    expect_none(&seen, &ANSWERS);
    expect_none(&seen, &[INSTEAD, "Remove the message"]);
}
