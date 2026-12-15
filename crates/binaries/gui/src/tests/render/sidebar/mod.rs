//! The sidebar matches the mockups: one grouped list, quiet status, few entries.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::SessionStatus;
use iced::{Size, mouse};

use crate::app::App;
use crate::persist::UiState;

use super::harness::Harness;

fn texts(app: &App) -> Vec<String> {
    let ctx = app.view_ctx();
    let mut harness = Harness::new(crate::sidebar::view(app, ctx), 300, 700);
    harness.measure().text().map(str::to_owned).collect()
}

fn demo() -> App {
    let model = crate::demo::model().expect("demo snapshots");
    let mut state = UiState::default();
    state.settings.reduce_motion = true;
    App::new(model, state, true, None)
}

fn count(text: &[String], needle: &str) -> usize {
    text.iter().filter(|t| t.as_str() == needle).count()
}

#[test]
fn lists_each_session_once_with_the_few_entries_the_mockup_has() {
    let app = demo();
    let text = texts(&app);
    for title in app.model.list.sessions.iter().map(|s| s.title.as_str()) {
        assert!(count(&text, title) <= 1, "{title} listed twice: {text:?}");
    }
    for wanted in ["New session", "Open project", "Settings"] {
        assert_eq!(count(&text, wanted), 1, "{wanted} missing: {text:?}");
    }
    for gone in [
        "RECENT",
        "Masters",
        "Manage",
        "Idle",
        "Connect another device",
        "Session settings",
    ] {
        assert_eq!(count(&text, gone), 0, "{gone} still shown: {text:?}");
    }
}

#[test]
fn status_is_named_only_when_it_matters() {
    let mut app = demo();
    for session in &mut std::sync::Arc::make_mut(&mut app.model).list.sessions {
        session.status = SessionStatus::Idle;
        session.pending_approvals = 0;
    }
    let text = texts(&app);
    // The demo transcript of the first session is waiting on an approval.
    for word in ["Working", "Failed"] {
        assert_eq!(count(&text, word), 0, "{word} on an idle list: {text:?}");
    }
    let states = [
        (SessionStatus::Running, "Working"),
        (SessionStatus::AwaitingApproval, "Needs you"),
        (SessionStatus::Error, "Failed"),
    ];
    for (status, word) in states {
        std::sync::Arc::make_mut(&mut app.model).list.sessions[1].status = status;
        assert!(count(&texts(&app), word) >= 1, "{word} not shown");
    }
}
