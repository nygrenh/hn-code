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

mod quiet;

fn app() -> App {
    let model = crate::demo::model().unwrap();
    let mut app = App::new(model, UiState::default(), true, None);
    crate::demo::show_sample(&mut app);
    app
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

#[test]
fn a_write_approval_previews_the_change() {
    let seen = texts(&app(), false);
    for wanted in [
        "Adds 2 lines, removes 2",
        "//! The palette.",
        "Old commands were listed twice",
    ] {
        assert!(has(&seen, wanted), "missing {wanted}");
    }
}

#[test]
fn a_command_names_its_subfolder_in_its_card_and_row() {
    use client_state::view::{ContentView, TranscriptEntry};
    let shown = |args: &str, asks: bool| {
        let mut model = crate::demo::model().unwrap();
        for view in model.transcripts.values_mut() {
            for turn in &mut std::sync::Arc::make_mut(view).turns {
                for entry in &mut std::sync::Arc::make_mut(turn).entries {
                    if let TranscriptEntry::Tool(call) = entry
                        && call.approval.is_some()
                    {
                        call.tool = "run_command".into();
                        call.args = ContentView::Inline(args.to_owned());
                        if !asks {
                            call.approval = None;
                        }
                    }
                }
            }
        }
        texts(&App::new(model, UiState::default(), true, None), false)
    };
    let below = r#"{"cwd":"crates/foo","command":"cargo test"}"#;
    let card = shown(below, true);
    assert!(card.iter().any(|text| text == "cargo test"), "{card:?}");
    assert!(card.iter().any(|text| text == "in crates/foo"), "{card:?}");
    let row = shown(below, false);
    assert!(has(&row, "cargo test (in crates/foo)"), "{row:?}");
    let top = shown(r#"{"command":"cargo test"}"#, true);
    assert!(!has(&top, "in crates/foo"), "{top:?}");
}

#[test]
fn a_finished_turn_sums_up_its_changes_and_opens_onto_the_files() {
    use client_state::re_exports::BlobDigest;
    use client_state::view::{BlobRefView, DiffFileView, DiffSummaryView, FileChange, TurnState};
    let mut model = crate::demo::model().unwrap();
    for view in model.transcripts.values_mut() {
        for turn in &mut std::sync::Arc::make_mut(view).turns {
            if let TurnState::Finished(finish) = &mut std::sync::Arc::make_mut(turn).state {
                finish.changes = Some(Box::new(DiffSummaryView {
                    blob: BlobRefView {
                        digest: BlobDigest::of(b"diff"),
                        size: 4,
                        media_type: "text/plain".into(),
                    },
                    files: vec![DiffFileView {
                        path: "src/calc.py".into(),
                        change: FileChange::Modified,
                        insertions: 3,
                        deletions: 1,
                    }],
                    files_total: 2,
                    insertions: 5,
                    deletions: 2,
                }));
            }
        }
    }
    let mut app = App::new(model, UiState::default(), true, None);
    let seen = texts(&app, false);
    assert!(has(&seen, "Changed"));
    assert!(has(&seen, "2 files"));
    assert!(has(&seen, "+5"));
    assert!(!has(&seen, "src/calc.py"), "the file list starts closed");
    let session = app.active.unwrap();
    let turn = app
        .model
        .transcript(session)
        .unwrap()
        .turns
        .iter()
        .find(|turn| matches!(turn.state, TurnState::Finished(_)))
        .unwrap()
        .id;
    let key = RowKey {
        session,
        row: RowId::Changes(turn),
    };
    drop(app.update(Message::ToggleRow(key)));
    let seen = texts(&app, false);
    assert!(has(&seen, "src/calc.py"));
    assert!(has(&seen, "and 1 more"));
}
