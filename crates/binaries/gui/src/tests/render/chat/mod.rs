//! The chat transcript: collapsed rows, expansion, thoughts and the approval card.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{TranscriptEntry, TurnOverrides};
use iced::Size;

use crate::app::{App, Message};
use crate::conversation::keys::{RowId, RowKey};
use crate::persist::UiState;
use crate::theme::Pal;

use super::harness::{Harness, software_renderer, write_png};

fn app() -> App {
    App::new(
        crate::demo::model().unwrap(),
        UiState::default(),
        true,
        None,
    )
}

fn texts(app: &App, dark: bool) -> Vec<String> {
    let mut harness = Harness::with_renderer(app.view(), 1100, 1400, software_renderer());
    let probe = harness.measure();
    let texts = probe.text().map(str::to_owned).collect();
    let pixmap = harness.draw(Pal::new(dark), iced::mouse::Cursor::Unavailable);
    if let Some(directory) = std::env::var_os("HN_CODE_RENDER_PNG_DIR") {
        let theme = if dark { "dark" } else { "light" };
        write_png(
            &pixmap,
            std::path::Path::new(&directory),
            &format!("chat-{theme}"),
        );
    }
    texts
}

fn tool_key(app: &App, name: &str) -> RowKey {
    let session = app.active.unwrap();
    let view = app.model.transcript(session).unwrap();
    let id = view
        .turns
        .iter()
        .flat_map(|turn| &turn.entries)
        .find_map(|entry| match entry {
            TranscriptEntry::Tool(tool) if tool.tool == name => Some(tool.id),
            _ => None,
        })
        .unwrap();
    RowKey {
        session,
        row: RowId::Tool(id),
    }
}

fn has(texts: &[String], needle: &str) -> bool {
    texts.iter().any(|text| text.contains(needle))
}

#[test]
fn tool_rows_are_one_collapsed_line_each() {
    let app = app();
    for dark in [false, true] {
        let seen = texts(&app, dark);
        for expected in [
            "Read",
            "Edited",
            "Ran",
            "cargo nextest run -p hn-code-gui dock",
        ] {
            assert!(has(&seen, expected), "dark={dark}: missing {expected}");
        }
        assert!(!has(&seen, "PASS dock::tree"), "output stays collapsed");
        assert!(!has(&seen, "0.62"), "the diff stays collapsed");
        assert!(!has(&seen, "exit code 0"), "no duplicated summary line");
    }
}

#[test]
fn opening_a_row_shows_its_output_or_diff_once() {
    let mut app = app();
    drop(app.update(Message::ToggleRow(tool_key(&app, "run_command"))));
    drop(app.update(Message::ToggleRow(tool_key(&app, "edit"))));
    let seen = texts(&app, true);
    let count = |needle: &str| seen.iter().filter(|text| text.contains(needle)).count();
    assert_eq!(count("PASS dock::tree"), 1);
    assert_eq!(count("0.62"), 1);
    drop(app.update(Message::ToggleRow(tool_key(&app, "run_command"))));
    assert!(!has(&texts(&app, true), "PASS dock::tree"));
}

#[test]
fn thoughts_are_one_quiet_line() {
    let seen = texts(&app(), false);
    assert!(has(&seen, "The user asks about the split tree"));
    assert!(!has(&seen, "Thought"), "no boxed title");
}

#[test]
fn a_pending_approval_asks_about_the_action() {
    let seen = texts(&app(), false);
    assert!(has(&seen, "Let hn-code write this file?"));
    assert!(has(&seen, "Waiting for you"));
    assert!(has(&seen, "Connect hn-code to answer"));
    assert!(!has(&seen, "needs approval"), "the old card is gone");
    assert!(!has(&seen, "network"), "no network option");
}

#[test]
fn a_connected_card_offers_the_three_answers() {
    let (app, _recorder) = crate::tests::live::connected();
    let seen = texts(&app, false);
    for label in ["Allow once", "Allow for this session", "Don't allow"] {
        assert!(seen.iter().any(|text| text == label), "missing {label}");
    }
    assert!(!has(&seen, "Connect hn-code to answer"));
}

#[test]
fn the_composer_offers_no_overrides_until_the_master_reports() {
    let app = app();
    let (modes, _) = app.mode_picker();
    assert!(modes.is_empty());
    assert_eq!(
        app.catalog.overrides(app.active.unwrap()),
        TurnOverrides::default()
    );
}
