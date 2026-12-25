//! The question which model writes a summary: what is read, sent and told, and when.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::DeviceId;
use client_state::view::{
    Actor, AttentionEntry, AttentionState, ChoiceEnd, ChoiceWork, Intent, IntentReply, ItemState,
    Mode, Mutation, Q, ReadRequest, SummaryWriter, SyncState, TurnOverrides, WithdrawnReason,
};

use crate::app::{App, Message};
use crate::choices::ChoiceMsg;
use crate::demo::choice::{
    NO_KEY, REQUEST, asked, choice_id, hosted, local, question, read, read_for,
};
use crate::tests::render::plans::show;

use super::queue::{entry, item, queue_view, show as show_queue};
use super::{Recorder, connected};

/// The reads of a question among everything that was sent.
fn reads(recorder: &Recorder) -> Vec<client_state::re_exports::SummaryChoiceId> {
    let sent = recorder.take().into_iter();
    sent.filter_map(|intent| match intent {
        Intent::Read(ReadRequest::ReadSummaryChoice { choice, .. }) => Some(choice),
        _ => None,
    })
    .collect()
}

fn answers(recorder: &Recorder) -> Vec<Mutation> {
    let sent = recorder.take().into_iter();
    sent.filter_map(|intent| match intent {
        Intent::Mutate(mutation) => Some(mutation),
        _ => None,
    })
    .collect()
}

fn know(app: &mut App, n: u8, reply: client_state::view::SummaryChoiceView) {
    let session = app.active.unwrap();
    let choice = choice_id(n);
    let mut model = (*app.model).clone();
    model.set_read(
        ReadRequest::ReadSummaryChoice { session, choice },
        Ok(IntentReply::SummaryChoice(Box::new(reply))),
    );
    drop(app.update(Message::Snapshot(Arc::new(model))));
}

fn waiting() -> (App, Arc<Recorder>) {
    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    show(&mut app, asked(session, 1, None).unwrap());
    assert_eq!(reads(&recorder), [choice_id(1)]);
    know(
        &mut app,
        1,
        read(1, hosted(Some(63)).unwrap(), local().unwrap()),
    );
    assert_eq!(reads(&recorder), []);
    (app, recorder)
}

#[test]
fn an_answer_goes_out_for_the_question_that_was_shown() {
    let (mut app, recorder) = waiting();
    let session = app.active.unwrap();
    let answer = |n| Message::Choice(ChoiceMsg::Answer(session, choice_id(n), SummaryWriter::Old));
    // A click that was on its way when the question changed.
    drop(app.update(answer(7)));
    assert_eq!(answers(&recorder), []);
    drop(app.update(answer(1)));
    let sent = Mutation::RespondSummaryChoice {
        session,
        choice: choice_id(1),
        writer: SummaryWriter::Old,
    };
    assert_eq!(answers(&recorder), [sent]);
    drop(app.update(Message::Choice(ChoiceMsg::Remove(session, REQUEST))));
    let sent = Mutation::CancelQueueItem {
        session,
        item: REQUEST,
        expected_revision: None,
    };
    assert_eq!(answers(&recorder), [sent]);
}

#[test]
fn a_model_that_cannot_be_used_is_not_sent_as_an_answer() {
    let (mut app, recorder) = waiting();
    let session = app.active.unwrap();
    super::type_text(&mut app, "half a thought");
    drop(app.update(Message::Send));
    assert_eq!(answers(&recorder), [], "the hidden draft stays");
    know(&mut app, 1, read(1, NO_KEY, local().unwrap()));
    let answer = ChoiceMsg::Answer(session, choice_id(1), SummaryWriter::Old);
    drop(app.update(Message::Choice(answer)));
    assert_eq!(answers(&recorder), []);
    drop(app.update(Message::Choice(ChoiceMsg::Reread)));
    assert_eq!(reads(&recorder), [choice_id(1)]);
}

#[test]
fn it_is_read_again_after_a_reconnect_and_after_a_profile_changed() {
    let (mut app, recorder) = waiting();
    let session = app.active.unwrap();
    let mut view = asked(session, 1, None).unwrap();
    view.sync = SyncState::Detached;
    show(&mut app, view.clone());
    assert_eq!(reads(&recorder), [], "nobody answers now");
    view.sync = SyncState::Live;
    show(&mut app, view);
    assert_eq!(reads(&recorder), [choice_id(1)], "the master restarted");

    let mut model = (*app.model).clone();
    let profiles = IntentReply::Profiles {
        profiles: Vec::new(),
        title_profile: None,
        servers: Vec::new(),
    };
    model.set_read(ReadRequest::ListProfiles(session.master()), Ok(profiles));
    drop(app.update(Message::Snapshot(Arc::new(model))));
    assert_eq!(reads(&recorder), [choice_id(1)]);
}

#[test]
fn the_answer_to_an_older_question_is_not_used_for_the_next() {
    let (mut app, recorder) = waiting();
    let session = app.active.unwrap();
    show(&mut app, asked(session, 2, None).unwrap());
    assert_eq!(reads(&recorder), [choice_id(2)]);
    let card = crate::choices::waiting(&app).unwrap();
    assert_eq!((card.id, card.answers().len()), (choice_id(2), 0));
}

#[test]
fn an_end_from_elsewhere_is_told_once() {
    let by = Actor::Device(DeviceId::from_bytes([9; 32]));
    let writer = SummaryWriter::New;
    for end in [
        ChoiceEnd::Answered { writer, by },
        ChoiceEnd::Withdrawn(WithdrawnReason::MessageGone),
    ] {
        let (mut app, _) = waiting();
        let session = app.active.unwrap();
        let cards = app.feedback.cards().len();
        for _ in 0..2 {
            show(&mut app, asked(session, 1, Some(end)).unwrap());
        }
        assert!(crate::choices::waiting(&app).is_none());
        assert_eq!(app.feedback.cards().len(), cards + 1);
    }
}

#[test]
fn the_waiting_request_says_what_it_waits_for() {
    let (mut app, _) = waiting();
    let session = app.active.unwrap();
    let mut request = item(session, 1, ItemState::Queued, 1);
    request.id = client_state::view::Q::new(session.master(), REQUEST);
    show_queue(&mut app, queue_view(session, vec![entry(request)]));
    let lines = crate::conversation::pending::waiting(&app, session);
    assert_eq!(lines[0].state, "Waiting for your choice");
}

#[test]
fn another_session_that_waits_is_counted_and_reached() {
    let (mut app, _) = connected();
    let session = app.active.unwrap();
    // Nothing waits here, so the shortcut leaves this session.
    let end = ChoiceEnd::Withdrawn(WithdrawnReason::MessageGone);
    show(&mut app, asked(session, 1, Some(end)).unwrap());
    let other = app.model.list.sessions[1].clone();
    let mut model = (*app.model).clone();
    model.attention.entries = vec![AttentionEntry {
        project: other.project,
        seq: 4,
        at: client_state::re_exports::Timestamp::from_unix_millis(0).unwrap(),
        resolved: None,
        state: AttentionState::AwaitingChoice {
            choice: choice_id(1),
            old_model: "openai/gpt-6".into(),
            new_model: "qwen3-32b".into(),
        },
        session: other.id,
    }];
    drop(app.update(Message::Snapshot(Arc::new(model))));
    assert_eq!(crate::choices::count(&app.model), 1);
    assert_eq!(crate::approvals::waiting_text(0, 0, 1), "1 question");
    assert_eq!(app.choice_elsewhere(), Some(other.id));
    drop(app.run_command(crate::app::CommandId::NextApproval));
    assert_eq!(app.active, Some(other.id));
}

#[test]
fn the_message_goes_to_the_previous_model_with_its_other_settings() {
    let (mut app, recorder) = waiting();
    let session = app.active.unwrap();
    let outlooks = || (hosted(Some(63)).unwrap(), local().unwrap());
    let (old, new) = outlooks();
    know(&mut app, 1, read_for(ChoiceWork::Message, 1, old, new));
    let leaf = app.model.transcript(session).unwrap().active_leaf.unwrap();
    let asked_about = question(1, leaf);
    let (old, new) = (asked_about.old.profile, asked_about.new.profile);
    let press = |item, profile| Message::Choice(ChoiceMsg::UseOldModel(session, item, profile));
    drop(app.update(press(REQUEST, old)));
    assert_eq!(answers(&recorder), [], "the queue is not there yet");
    let mut request = item(session, 1, ItemState::Queued, 5);
    request.id = Q::new(session.master(), REQUEST);
    request.overrides = Some(TurnOverrides {
        profile: Some(new),
        mode: Some(Mode::Ask),
    });
    show_queue(&mut app, queue_view(session, vec![entry(request)]));
    recorder.take();
    // A click that was meant for another message or model.
    let other = client_state::re_exports::ItemId::from_bytes([9; 16]);
    drop(app.update(press(other, old)));
    drop(app.update(press(REQUEST, new)));
    assert_eq!(answers(&recorder), []);
    drop(app.update(press(REQUEST, old)));
    let sent = Mutation::SetQueueItemOptions {
        session,
        item: REQUEST,
        expected_revision: 5,
        delivery: None,
        overrides: Some(TurnOverrides {
            profile: Some(old),
            mode: Some(Mode::Ask),
        }),
    };
    assert_eq!(answers(&recorder), [sent]);
    // A request for a summary cannot go to it.
    let (a, b) = outlooks();
    know(&mut app, 1, read(1, a, b));
    drop(app.update(press(REQUEST, old)));
    assert_eq!(answers(&recorder), []);
}
