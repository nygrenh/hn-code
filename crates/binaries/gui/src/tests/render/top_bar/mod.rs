//! The session title keeps a readable width in the top bar of a narrow window.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Size;

use crate::app::App;
use crate::persist::UiState;

use super::harness::Harness;

fn narrow_app(width: f32) -> App {
    let model = crate::demo::model().expect("demo snapshots");
    let mut state = UiState::default();
    state.settings.reduce_motion = true;
    state.sidebar = false;
    let mut app = App::new(model, state, true, None);
    app.viewport = Size::new(width, 700.0);
    let first = app.model.list.sessions.first().expect("demo session").id;
    app.active = Some(first);
    app
}

fn visible_title(app: &App) -> (String, String) {
    let row = app.model.row(app.active.expect("active")).expect("row");
    let session = crate::labels::session_label(&app.model, row, false);
    let full = crate::labels::with_master(&app.model, row.id.master(), session);
    let ctx = app.view_ctx();
    let mut harness = Harness::new(app.top_bar(ctx), 360, 80);
    let shown = harness
        .measure()
        .text()
        .find(|text| full.starts_with(*text))
        .map(str::to_owned)
        .unwrap_or_default();
    (full, shown)
}

#[test]
fn the_title_is_readable_at_360_px_with_the_sidebar_closed() {
    let app = narrow_app(360.0);
    let (full, shown) = visible_title(&app);
    let wanted = full.chars().count().min(12);
    assert!(
        shown.chars().count() >= wanted,
        "title {full:?} shows only {shown:?}"
    );
}
