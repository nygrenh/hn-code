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

fn with_waiting(mut app: App, waiting: u8) -> App {
    use client_state::re_exports::{ApprovalId, ProjectId, Timestamp};
    use client_state::view::{AttentionEntry, AttentionState};

    let session = app.active.expect("active");
    let model = std::sync::Arc::make_mut(&mut app.model);
    for n in 0..waiting {
        model.attention.entries.push(AttentionEntry {
            session,
            project: ProjectId::from_bytes([0; 16]),
            seq: 1000 + u64::from(n),
            at: Timestamp::from_unix_millis(1000).unwrap(),
            state: AttentionState::AwaitingApproval {
                approval: ApprovalId::from_bytes([n + 1; 16]),
                tool: "run_command".into(),
                args_preview: "{}".into(),
                count: 1,
            },
            resolved: None,
        });
    }
    app
}

fn top_bar_text(app: &App, width: u16) -> Vec<(String, String)> {
    let mut harness = Harness::new(app.top_bar(app.view_ctx()), width, 80);
    let measure = harness.measure();
    let everywhere = iced::Rectangle::new(iced::Point::ORIGIN, Size::new(f32::from(width), 80.0));
    measure
        .text_regions(everywhere, None)
        .map(|(bounds, label)| (format!("{bounds:?}"), label.to_owned()))
        .collect()
}

#[test]
fn counts_on_the_pane_toggles_never_move_the_top_bar() {
    for width in [360_u16, 700, 1200] {
        let closed = || {
            let mut app = narrow_app(f32::from(width));
            if app.workbench.is_visible(crate::dock::Pane::Activity) {
                app.workbench.toggle(crate::dock::Pane::Activity);
            }
            assert!(!app.workbench.is_visible(crate::dock::Pane::Activity));
            app
        };
        let quiet = closed();
        assert!(quiet.pane_count(crate::dock::Pane::Activity).is_none());
        let busy = with_waiting(closed(), 3);
        assert_eq!(
            busy.pane_count(crate::dock::Pane::Activity).map(|(n, _)| n),
            Some(3)
        );
        let before = top_bar_text(&quiet, width);
        let after = top_bar_text(&busy, width);
        assert!(!before.is_empty());
        // A narrow bar folds its actions into the overflow menu, so no pill shows.
        assert!(
            width < 600 || after.len() > before.len(),
            "no count at {width}"
        );
        // The pill adds its own text; everything else stays where it was.
        assert!(
            before.iter().all(|region| after.contains(region)),
            "{width}: {before:?} vs {after:?}"
        );
    }
}
