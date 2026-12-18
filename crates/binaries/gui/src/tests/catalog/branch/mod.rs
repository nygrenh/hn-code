//! Branch navigation picks the sibling's newest leaf; Regenerate and Edit &
//! resend act on the right turn.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::TurnId;
use client_state::view::{
    Intent, Mutation, SessionView, TurnFinish, TurnOutcome, TurnOverrides, TurnState, TurnView,
};
use iced::widget::text_editor;

use crate::app::App;
use crate::conversation::branch::{regenerate_target, switch_target};
use crate::model::Model;
use crate::projects::CatalogMsg;

use super::{app_with, cat};

fn finished(turn: &TurnView) -> TurnState {
    let TurnState::Finished(finish) = &turn.state else {
        panic!("the demo's first turn is finished");
    };
    TurnState::Finished(finish.clone())
}

fn child(of: &TurnView, n: u8, parent: TurnId) -> TurnView {
    let mut turn = of.clone();
    turn.id = TurnId::from_bytes([n; 16]);
    turn.parent = Some(parent);
    turn
}

/// The demo session with a fork under the first turn: `[t1, t2]` is active,
/// `t3 → t4` is a later sibling branch. Every turn is finished.
fn forked(active: &[u8]) -> (Model, [TurnId; 4]) {
    let mut model = crate::demo::model().unwrap();
    let session = model.newest().unwrap();
    let view = Arc::make_mut(model.transcripts.get_mut(&session).unwrap());
    let first = view.turns[0].as_ref().clone();
    let done = finished(&first);
    let mut second = view.turns[1].as_ref().clone();
    second.state = done.clone();
    let third = child(&first, 0x33, first.id);
    let fourth = child(&first, 0x44, third.id);
    let ids = [first.id, second.id, third.id, fourth.id];
    view.turns = vec![
        Arc::new(first),
        Arc::new(second),
        Arc::new(third),
        Arc::new(fourth),
    ];
    view.active_path = active.iter().map(|n| ids[usize::from(*n) - 1]).collect();
    view.active_leaf = view.active_path.last().copied();
    (model, ids)
}

fn view_of(app: &App) -> &SessionView {
    app.model.transcript(app.active.unwrap()).unwrap()
}

#[test]
fn switch_target_takes_the_siblings_newest_leaf_and_stops_at_either_end() {
    let (model, [t1, t2, t3, t4]) = forked(&[1, 2]);
    let view = model.transcript(model.newest().unwrap()).unwrap();
    assert_eq!(switch_target(view, t2, true), Some(t4));
    assert_eq!(switch_target(view, t2, false), None);
    assert_eq!(switch_target(view, t3, false), Some(t2));
    assert_eq!(switch_target(view, t3, true), None);
    assert_eq!(
        switch_target(view, t1, true),
        None,
        "the root has no sibling"
    );
}

#[test]
fn branch_next_sends_set_active_branch_to_the_newest_leaf() {
    let (model, [_, t2, _, t4]) = forked(&[1, 2]);
    let (mut app, recorder) = app_with(model);
    let session = app.active.unwrap();
    drop(app.view());
    cat(
        &mut app,
        CatalogMsg::Branch {
            session,
            turn: t2,
            later: false,
        },
    );
    assert!(recorder.intents().is_empty(), "no earlier sibling");
    cat(
        &mut app,
        CatalogMsg::Branch {
            session,
            turn: t2,
            later: true,
        },
    );
    assert_eq!(
        recorder.intents(),
        vec![Intent::Mutate(Mutation::SetActiveBranch {
            session,
            leaf: t4
        })]
    );
}

#[test]
fn regenerate_is_offered_only_for_a_finished_last_turn() {
    let demo = crate::demo::model().unwrap();
    let view = demo.transcript(demo.newest().unwrap()).unwrap();
    assert_eq!(regenerate_target(view), None, "the last turn still runs");
    let (model, [.., t4]) = forked(&[1, 3, 4]);
    let (mut app, recorder) = app_with(model);
    assert_eq!(regenerate_target(view_of(&app)), Some(t4));
    let session = app.active.unwrap();
    drop(app.view());
    cat(&mut app, CatalogMsg::Regenerate(session, t4));
    assert_eq!(
        recorder.intents(),
        vec![Intent::Mutate(Mutation::Regenerate {
            session,
            turn: t4,
            overrides: TurnOverrides::default(),
        })]
    );
}

#[test]
fn edit_and_resend_starts_from_the_message_and_sends_the_edit() {
    let (model, [_, t2, ..]) = forked(&[1, 2]);
    let (mut app, recorder) = app_with(model);
    let session = app.active.unwrap();
    cat(&mut app, CatalogMsg::EditStart(session, t2));
    let draft = app.layers.resend().unwrap();
    assert_eq!(
        draft.content.text().trim_end(),
        "Port it to hn-code with tests."
    );
    drop(app.view());
    for c in " Now.".chars() {
        let insert = text_editor::Action::Edit(text_editor::Edit::Insert(c));
        cat(&mut app, CatalogMsg::EditAction(insert));
    }
    cat(&mut app, CatalogMsg::EditSubmit);
    let sent = recorder.take();
    assert_eq!(
        sent.iter().map(|(_, intent)| intent).collect::<Vec<_>>(),
        vec![&Intent::Mutate(Mutation::EditAndResend {
            session,
            turn: t2,
            markdown: "Port it to hn-code with tests. Now.".into(),
            overrides: TurnOverrides::default(),
        })]
    );
    assert!(app.layers.resend().unwrap().sending.is_some());
    super::reply(&mut app, sent[0].0, client_state::view::IntentReply::Done);
    assert!(app.layers.resend().is_none());
}

#[test]
fn cancelled_or_emptied_edit_sends_nothing() {
    let (model, [_, t2, ..]) = forked(&[1, 2]);
    let (mut app, recorder) = app_with(model);
    let session = app.active.unwrap();
    cat(&mut app, CatalogMsg::EditStart(session, t2));
    cat(&mut app, CatalogMsg::EditCancel);
    cat(&mut app, CatalogMsg::EditSubmit);
    cat(&mut app, CatalogMsg::EditStart(session, t2));
    cat(
        &mut app,
        CatalogMsg::EditAction(text_editor::Action::SelectAll),
    );
    cat(
        &mut app,
        CatalogMsg::EditAction(text_editor::Action::Edit(text_editor::Edit::Delete)),
    );
    cat(&mut app, CatalogMsg::EditSubmit);
    assert!(recorder.intents().is_empty());
}

#[test]
fn a_failed_resend_shows_inside_the_editor_and_makes_no_card() {
    use client_state::view::{ClientEvent, IntentFailure, IntentStatus};

    let (model, [_, t2, ..]) = forked(&[1, 2]);
    let (mut app, recorder) = app_with(model);
    app.setup.finished = true;
    let session = app.active.unwrap();
    cat(&mut app, CatalogMsg::EditStart(session, t2));
    cat(&mut app, CatalogMsg::EditSubmit);
    let id = recorder.take()[0].0;
    drop(app.update(crate::app::Message::Client(ClientEvent::Intent {
        id,
        status: IntentStatus::Failed(IntentFailure::MasterUnavailable),
        action: None,
    })));
    let edit = app.layers.resend().expect("the editor stays open");
    assert!(edit.sending.is_none());
    assert!(app.feedback.is_empty(), "no card");
    assert!(crate::tests::shows(&app, "The edited message was not sent"));
    cat(
        &mut app,
        CatalogMsg::EditAction(text_editor::Action::Edit(text_editor::Edit::Insert('x'))),
    );
    assert!(!crate::tests::shows(
        &app,
        "The edited message was not sent"
    ));
}
