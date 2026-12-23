//! The logo follows the app model, draws in both themes, and remembers across restarts.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_logo::{
    Cells, Link, Memory, Moment, Seed, Seen, Stamp, Tier, Trust, VariantId, variants,
};
use client_state::re_exports::{ApprovalId, ProjectId, Timestamp};
use client_state::view::{AttentionEntry, AttentionState, SessionStatus};

use crate::app::{App, Message};
use crate::persist::UiState;

use crate::logo::LogoMsg;

use super::harness::{Harness, context, write_png};

mod watch;
mod widget;

fn demo() -> App {
    let model = crate::demo::model().expect("demo snapshots");
    let mut state = UiState::default();
    state.settings.reduce_motion = true;
    App::new(model, state, true, None)
}

/// As after the logo's first draw.
fn measured(mut app: App) -> App {
    drop(app.update(Message::Logo(LogoMsg::Measured(Cells::SIDEBAR))));
    app
}

/// The demo, with its active session waiting for an answer.
fn asking() -> App {
    let mut app = demo();
    let session = app.active.expect("demo opens a session");
    std::sync::Arc::make_mut(&mut app.model)
        .attention
        .entries
        .push(AttentionEntry {
            session,
            project: ProjectId::from_bytes([1; 16]),
            seq: 1,
            at: Timestamp::from_unix_millis(1000).expect("timestamp"),
            state: AttentionState::AwaitingApproval {
                approval: ApprovalId::from_bytes([5; 16]),
                tool: "run_command".into(),
                args_preview: r#"{"command":"TOKEN=hunter2 /usr/bin/cargo test"}"#.into(),
                count: 1,
            },
            resolved: None,
        });
    app
}

fn sidebar(app: &App) -> Vec<String> {
    let ctx = app.view_ctx();
    let mut harness = Harness::new(crate::sidebar::view(app, ctx), 300, 700);
    harness.measure().text().map(str::to_owned).collect()
}

#[test]
fn the_sidebar_head_asks_what_the_model_waits_on() {
    let mut app = measured(asking());
    drop(app.logo_sync());
    let text = sidebar(&app);
    assert!(text.iter().any(|t| t.contains("[y/N]")), "{text:?}");
    assert!(!text.iter().any(|t| t.contains("hunter2")), "{text:?}");
}

#[test]
fn a_quiet_model_reads_as_the_plain_prompt() {
    let mut app = measured(demo());
    let model = std::sync::Arc::make_mut(&mut app.model);
    for session in &mut model.list.sessions {
        session.status = SessionStatus::Idle;
    }
    model
        .attention
        .entries
        .retain(|entry| !matches!(entry.state, AttentionState::AwaitingApproval { .. }));
    drop(app.logo_sync());
    let state = app.logo.director().state();
    assert_eq!((state.link, state.trust), (Link::Up, Trust::Ask));
    assert!(state.pending.is_none());
    let text = sidebar(&app);
    assert!(text.iter().any(|t| t.contains("hn-code")), "{text:?}");
}

#[test]
fn every_message_leaves_the_logo_in_step_with_the_model() {
    let mut app = measured(asking());
    drop(app.update(Message::Noop));
    assert!(app.logo.director().state().pending.is_some());
    std::sync::Arc::make_mut(&mut app.model)
        .attention
        .entries
        .clear();
    drop(app.update(Message::Noop));
    assert!(app.logo.director().state().pending.is_none());
}

#[test]
fn memory_round_trips_through_its_file() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let path = crate::config::logo_path(dir.path());
    let id = variants().next().expect("a variant").id;
    let mut memory = Memory {
        seed: Seed(7),
        plays: 3,
        rooted: true,
        denied: Some(Stamp::new(9)),
        ..Memory::default()
    };
    memory.seen.insert(
        id,
        Seen {
            count: 2,
            last: Stamp::new(5),
        },
    );
    memory.recent.insert(Moment::Launch, vec![id]);
    memory.tiers.insert(Tier::Rare, Stamp::new(11));
    crate::persist::save_logo(&path, &memory).expect("saved");
    assert_eq!(crate::persist::load_logo(&path, Seed(1)), memory);
}

#[test]
fn an_unreadable_memory_starts_over() {
    let dir = tempfile::tempdir().expect("temporary directory");
    let path = crate::config::logo_path(dir.path());
    let fresh = Memory {
        seed: Seed(1),
        ..Memory::default()
    };
    assert_eq!(crate::persist::load_logo(&path, Seed(1)), fresh);
    std::fs::write(&path, b"not json").expect("written");
    assert_eq!(crate::persist::load_logo(&path, Seed(1)), fresh);
    assert!(VariantId::find("no-such-variant").is_none());
}

/// PNGs go to `HN_CODE_RENDER_PNG_DIR` for review.
#[test]
fn the_lab_and_the_sidebar_head_draw_in_both_themes() {
    let output = std::env::var_os("HN_CODE_RENDER_PNG_DIR").map(std::path::PathBuf::from);
    let lab = crate::gallery::Lab::new();
    let app = demo();
    for dark in [false, true] {
        let ctx = context(iced::Size::new(900.0, 1400.0), dark, 1.0);
        let theme = if dark { "dark" } else { "light" };
        let mut harness = Harness::new(crate::gallery::logo_lab(&lab, ctx), 900, 1400);
        let text: Vec<_> = harness.measure().text().map(str::to_owned).collect();
        for info in variants() {
            assert!(
                text.iter().any(|t| t == info.id.name()),
                "{}",
                info.id.name()
            );
        }
        let pixmap = harness.draw(ctx.pal, iced::mouse::Cursor::Unavailable);
        if let Some(directory) = &output {
            write_png(&pixmap, directory, &format!("logo-lab-{theme}"));
        }
        let mut harness = Harness::new(crate::sidebar::view(&app, ctx), 300, 200);
        let pixmap = harness.draw(ctx.pal, iced::mouse::Cursor::Unavailable);
        if let Some(directory) = &output {
            write_png(&pixmap, directory, &format!("logo-sidebar-{theme}"));
        }
    }
}
