//! Esc and window close agree on what would be lost.
use crate::prelude::*;

use client_state::re_exports::{ApprovalId, SessionId, TurnId};
use client_state::view::Q;
use iced::keyboard::{self, Key, Location, Modifiers, key};
use iced::widget::text_editor;

use super::Unsaved;
use crate::app::{App, Confirmation, Message, NameEdit};
use crate::approvals::Draft;
use crate::connection::ConnMsg;
use crate::persist::UiState;
use crate::projects::EditDraft;

fn app() -> App {
    let model = crate::demo::model().unwrap();
    App::new(model, UiState::default(), true, None)
}

fn escape(app: &mut App) {
    let named = Key::Named(key::Named::Escape);
    let event = keyboard::Event::KeyPressed {
        key: named.clone(),
        modified_key: named,
        physical_key: key::Physical::Code(key::Code::Escape),
        location: Location::Standard,
        modifiers: Modifiers::default(),
        text: None,
        repeat: false,
    };
    drop(app.update(Message::Key(event, iced::event::Status::Ignored)));
}

/// The top layer of `make()` is `expected`, and both Esc and close act on it.
fn check(make: impl Fn() -> App, expected: Unsaved) {
    let mut closing = make();
    assert_eq!(closing.unsaved(closing.layers.top().unwrap()), expected);
    drop(closing.close_requested(iced::window::Id::unique()));
    let counted = closing.layers.close_consent().map(|p| p.dirty_layers);
    // A clean close goes straight through; a connect attempt is waited for first.
    if expected == Unsaved::Clean {
        assert_eq!(counted, None);
    } else if !closing.connection.starting_local {
        assert_eq!(counted, Some(1));
    }

    let mut app = make();
    let owner = app.layers.focus_key().unwrap();
    escape(&mut app);
    match expected {
        Unsaved::Clean => assert!(app.layers.layer(owner).is_none()),
        Unsaved::Busy => assert_eq!(app.layers.focus_key(), Some(owner)),
        Unsaved::Dirty => assert_eq!(app.layers.confirmation(), Some(&Confirmation::Discard)),
    }
}

fn session(app: &App) -> Q<SessionId> {
    app.active.unwrap()
}

#[test]
fn a_rename_is_dirty_only_by_what_was_typed() {
    for (typed, expected) in [("old", Unsaved::Clean), ("new", Unsaved::Dirty)] {
        let make = || {
            let mut app = app();
            let gone = Q::new(session(&app).master(), SessionId::from_bytes([0xee; 16]));
            let mut edit = NameEdit::new(gone, "old".into());
            edit.name = typed.into();
            app.layers.set_session_rename(Some(edit));
            app
        };
        check(make, expected);
    }
}

#[test]
fn whitespace_typed_into_a_resend_is_dirty() {
    for (content, expected) in [("text", Unsaved::Clean), ("text  ", Unsaved::Dirty)] {
        let make = || {
            let mut app = app();
            let edit = EditDraft {
                session: session(&app),
                turn: TurnId::from_bytes([3; 16]),
                content: text_editor::Content::with_text(content),
                original: "text".into(),
                sending: None,
                failure: None,
            };
            app.layers.set_resend(Some(edit));
            app
        };
        check(make, expected);
    }
}

#[test]
fn whitespace_typed_as_a_deny_reason_is_dirty() {
    for (reason, expected) in [("", Unsaved::Clean), ("  ", Unsaved::Dirty)] {
        let make = || {
            let mut app = app();
            let key = (session(&app), ApprovalId::from_bytes([5; 16]));
            app.layers
                .set_approval_editor(Some((key, Draft::Deny(reason.into()))));
            app
        };
        check(make, expected);
    }
}

#[test]
fn a_connect_form_is_busy_while_the_local_master_starts() {
    let make = || {
        let mut app = app();
        drop(app.update(Message::Connection(ConnMsg::Open)));
        drop(app.update(Message::Connection(ConnMsg::AddOpen)));
        app.connection.starting_local = true;
        app
    };
    check(make, Unsaved::Busy);
}
