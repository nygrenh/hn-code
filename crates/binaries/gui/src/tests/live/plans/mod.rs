//! Answers to plans: what is sent, who won, reconnects and the keyboard.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_present::PlanChoice;
use client_state::re_exports::Timestamp;
use client_state::view::{
    AttentionEntry, AttentionState, Intent, IntentId, Mutation, MutationKind, PendingState,
    PendingView, PlanAnswer, PlanStart, SyncState,
};

use crate::app::{App, Message};
use crate::demo::plan::{PLAN, Stage, plan_id, planned};
use crate::plans::{Key, MAX_NOTE, PlanMsg, note_id, waiting};
use crate::tests::render::harness::Harness;
use crate::tests::render::plans::show;

use super::{Recorder, connected};

fn at(stage: Stage) -> (App, Arc<Recorder>, Key) {
    let (mut app, recorder) = connected();
    let session = app.active.unwrap();
    let by = client_state::view::Actor::Master;
    show(&mut app, planned(session, stage, by, PLAN).unwrap());
    recorder.take();
    (app, recorder, (session, plan_id(1)))
}

fn send(app: &mut App, msg: PlanMsg) {
    drop(app.update(Message::Plan(msg)));
}

fn leaf(app: &App) -> client_state::re_exports::TurnId {
    let view = app.model.transcript(app.active.unwrap()).unwrap();
    view.active_leaf.unwrap()
}

fn answers(recorder: &Recorder) -> Vec<Intent> {
    recorder
        .take()
        .into_iter()
        .filter(|intent| matches!(intent, Intent::Mutate(Mutation::RespondPlan { .. })))
        .collect()
}

#[test]
fn an_answer_names_what_the_user_saw_and_goes_out_once() {
    let (mut app, recorder, key) = at(Stage::Waiting);
    let leaf = leaf(&app);
    send(&mut app, PlanMsg::Note(key, String::from(" keep the API ")));
    send(&mut app, PlanMsg::Answer(key, leaf, PlanChoice::Fresh));
    Arc::make_mut(&mut app.model).test_pending.insert(
        crate::plans::target(key),
        PendingView {
            intent: IntentId::new(1),
            kind: MutationKind::RespondPlan,
            state: PendingState::Queued,
        },
    );
    send(&mut app, PlanMsg::Answer(key, leaf, PlanChoice::Fresh));
    assert_eq!(
        answers(&recorder),
        [Intent::Mutate(Mutation::RespondPlan {
            session: key.0,
            plan: key.1,
            expected_leaf: leaf,
            answer: PlanAnswer::Accept {
                start: PlanStart::Fresh,
                note: Some(String::from("keep the API")),
            },
        })]
    );
}

#[test]
fn a_note_outlives_a_refusal_but_not_the_plan() {
    let (mut app, _, key) = at(Stage::Waiting);
    send(&mut app, PlanMsg::Note(key, "é".repeat(MAX_NOTE)));
    assert_eq!(app.plans.note(key).len(), MAX_NOTE);
    let same = Arc::clone(&app.model);
    drop(app.update(Message::Snapshot(same)));
    assert!(!app.plans.note(key).is_empty());
    let accepted = Stage::Accepted(PlanStart::Continue, "");
    let by = client_state::view::Actor::Master;
    show(&mut app, planned(key.0, accepted, by, PLAN).unwrap());
    assert_eq!(app.plans.note(key), "");
}

#[test]
fn an_answer_to_a_plan_decided_elsewhere_is_not_sent() {
    let (mut app, recorder, key) = at(Stage::Accepted(PlanStart::Continue, ""));
    let leaf = leaf(&app);
    send(&mut app, PlanMsg::Answer(key, leaf, PlanChoice::Here));
    assert_eq!(answers(&recorder), []);
}

#[test]
fn a_replay_shows_no_question_until_it_caught_up() {
    let by = client_state::view::Actor::Master;
    let session = crate::demo::model().unwrap().newest().unwrap();
    let mut view = planned(session, Stage::Waiting, by, PLAN).unwrap();
    assert!(waiting(&view).is_some());
    view.sync = SyncState::CatchingUp;
    assert!(waiting(&view).is_some(), "nothing new after a reconnect");
    view.server_head_seq = view.head_seq + 1;
    assert!(waiting(&view).is_none(), "newer events may hold the answer");
    view.sync = SyncState::Detached;
    assert!(waiting(&view).is_some(), "offline shows what is known");
}

#[test]
fn the_keyboard_reaches_the_note_but_enter_answers_nothing() {
    use iced::keyboard::{Event, Key as Pressed, Location, Modifiers, key};
    let (mut app, recorder, key) = at(Stage::Waiting);
    app.viewport = iced::Size::new(1100.0, 900.0);
    let task = app.run_command(crate::app::CommandId::NextApproval);
    let enter = iced::Event::Keyboard(Event::KeyPressed {
        key: Pressed::Named(key::Named::Enter),
        modified_key: Pressed::Named(key::Named::Enter),
        physical_key: key::Physical::Code(key::Code::Enter),
        location: Location::Standard,
        modifiers: Modifiers::empty(),
        text: None,
        repeat: false,
    });
    let mut harness = Harness::new(app.view(), 1100, 900);
    harness.apply(task);
    let probe = harness.measure();
    assert_eq!(
        probe.focused,
        [iced::advanced::widget::Id::from(note_id(key))]
    );
    let sent = harness.send(&[enter], iced::mouse::Cursor::Unavailable);
    drop(harness);
    for message in sent {
        drop(app.update(message));
    }
    assert_eq!(answers(&recorder), []);
}

#[test]
fn a_plan_waiting_elsewhere_marks_its_session_and_can_be_reached() {
    let (mut app, _, _) = at(Stage::Accepted(PlanStart::Continue, ""));
    let other = app.model.list.sessions[1].clone();
    let mut model = (*app.model).clone();
    let entry = AttentionEntry {
        session: other.id,
        project: other.project,
        seq: 4,
        at: Timestamp::from_unix_millis(0).unwrap(),
        state: AttentionState::PlanReady {
            plan: plan_id(7),
            turn: Some(client_state::re_exports::TurnId::from_bytes([7; 16])),
            title: String::from("Split the actor"),
        },
        resolved: None,
    };
    model.attention.entries.push(entry);
    drop(app.update(Message::Snapshot(Arc::new(model))));
    assert!(app.plans.is_ready(other.id));
    assert_eq!(crate::plans::count(&app.model), 1);
    assert_eq!(
        crate::approvals::waiting_text(2, 1, 0),
        "2 approvals, 1 plan"
    );
    drop(app.run_command(crate::app::CommandId::NextApproval));
    assert_eq!(app.active, Some(other.id));
}
