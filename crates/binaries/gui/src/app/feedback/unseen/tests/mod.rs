//! The "new" marker: set by an unseen finish, cleared once the session is opened.
#![expect(
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

use client_state::re_exports::TurnId;
use client_state::view::{Notification, NotifyKind};

use crate::app::feedback::Window;
use crate::app::{App, Event};
use crate::persist::UiState;

fn app() -> App {
    let model = crate::demo::model().expect("demo snapshots");
    App::new(model, UiState::default(), true, None)
}

fn finished(app: &App, index: usize) -> Event {
    let row = &app.model.list.sessions[index];
    Event::Attention(Notification {
        session: row.id,
        project: row.project,
        kind: NotifyKind::TurnFinished {
            turn: TurnId::from_bytes([1; 16]),
        },
    })
}

#[test]
fn an_unseen_finish_marks_the_session_until_it_is_opened() {
    let mut app = app();
    assert!(app.model.list.sessions.len() > 1);
    let (shown, other) = (app.model.list.sessions[0].id, app.model.list.sessions[1].id);
    app.active = Some(shown);
    let event = finished(&app, 1);
    app.report(event);
    assert!(app.feedback.is_unseen(other));
    drop(app.feedback_sync());
    assert!(app.feedback.is_unseen(other));
    app.active = Some(other);
    drop(app.feedback_sync());
    assert!(!app.feedback.is_unseen(other));
}

#[test]
fn a_finish_the_user_is_looking_at_is_not_marked() {
    let mut app = app();
    let shown = app.model.list.sessions[0].id;
    app.active = Some(shown);
    let event = finished(&app, 0);
    app.report(event);
    assert!(!app.feedback.is_unseen(shown));
}

#[test]
fn a_finish_while_the_window_is_away_is_marked_and_cleared_on_return() {
    let mut app = app();
    let shown = app.model.list.sessions[0].id;
    app.active = Some(shown);
    app.feedback.set_window(Window::Away);
    let event = finished(&app, 0);
    app.report(event);
    assert!(app.feedback.is_unseen(shown));
    app.feedback.set_window(Window::Focused);
    drop(app.feedback_sync());
    assert!(!app.feedback.is_unseen(shown));
}
