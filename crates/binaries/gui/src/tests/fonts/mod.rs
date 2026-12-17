//! One font source, a bounded database, and no reshaping of unchanged text.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use client_state::view::{BlockState, TranscriptEntry};
use iced::advanced::graphics::text::cosmic_text::fontdb;
use iced::widget::text_editor::{Action, Edit};
use iced::{Event, Point, mouse, window};

use super::render::harness::{Harness, context};
use crate::app::{App, Message};
use crate::fonts;
use crate::persist::UiState;

/// Code that may name fonts or shape text: the font module, and `Line`, which keeps its paragraph.
const RULES: [(&str, &[&str]); 7] = [
    ("Font::MONOSPACE", &["fonts/"]),
    ("Family::Monospace", &["fonts/"]),
    ("Font::with_name", &["fonts/"]),
    ("Family::Name", &["fonts/"]),
    ("..Font::", &["fonts/"]),
    ("Paragraph::with_text", &["fonts/", "ui/line/"]),
    ("fill_text(", &[]),
];

fn check(dir: &Path, root: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).expect("source directory") {
        let path = entry.expect("source entry").path();
        let name = path
            .strip_prefix(root)
            .expect("under src")
            .to_string_lossy()
            .replace('\\', "/");
        if name.starts_with("tests") || name.contains("/tests") {
            continue;
        }
        if path.is_dir() {
            check(&path, root, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let source = std::fs::read_to_string(&path).expect("source file");
            for (token, allowed) in RULES {
                if source.contains(token) && !allowed.iter().any(|dir| name.starts_with(dir)) {
                    found.push(format!("{name}: {token}"));
                }
            }
        }
    }
}

#[test]
fn only_the_font_module_names_fonts_or_shapes_painted_text() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    check(&root, &root, &mut found);
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn every_font_used_has_an_exact_bundled_face() {
    let db = fonts::curated(&fontdb::Database::new());
    let sans = fontdb::Family::Name(fonts::UI_FAMILY);
    let mono = fontdb::Family::Name(fonts::CODE_FAMILY);
    let (normal, italic) = (fontdb::Style::Normal, fontdb::Style::Italic);
    for (family, weight, style) in [
        (sans, 400, normal),
        (sans, 600, normal),
        (sans, 400, italic),
        (sans, 600, italic),
        (mono, 400, normal),
        (mono, 600, normal),
        (mono, 700, normal),
    ] {
        let exact = db.faces().any(|face| {
            face.weight.0 == weight
                && face.style == style
                && face
                    .families
                    .iter()
                    .any(|(name, _)| fontdb::Family::Name(name) == family)
        });
        assert!(exact, "{family:?} {weight} {style:?}");
    }
    assert_eq!(
        db.family_name(&fontdb::Family::Monospace),
        fonts::CODE_FAMILY
    );
}

#[test]
fn a_large_system_font_set_stays_out_of_the_database() {
    let dir = tempfile::tempdir().expect("font directory");
    let mono = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/NotoSansMono-Regular.ttf");
    for n in 0..200 {
        std::fs::copy(&mono, dir.path().join(format!("{n}.ttf"))).expect("font copy");
    }
    let mut system = fontdb::Database::new();
    system.load_fonts_dir(dir.path());
    assert_eq!(system.len(), 200);
    let bundled = fonts::curated(&fontdb::Database::new()).len();
    assert_eq!(fonts::curated(&system).len(), bundled);
}

thread_local! {
    /// The runs cosmic-text shaped on this thread.
    static SHAPED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Shaping;

impl log::Log for Shaping {
    fn enabled(&self, data: &log::Metadata<'_>) -> bool {
        data.target().starts_with("cosmic_text::shape")
    }

    fn log(&self, record: &log::Record<'_>) {
        let line = record.args().to_string();
        if self.enabled(record.metadata())
            && let Some(run) = line.trim_start().strip_prefix("Run ")
        {
            SHAPED.with_borrow_mut(|runs| runs.push(run.to_owned()));
        }
    }

    fn flush(&self) {}
}

fn shaped() -> Vec<String> {
    SHAPED.take()
}

const WIDTH: u16 = 1100;
const HEIGHT: u16 = 760;

/// Only non-ASCII text goes through the traced shaper in iced's text widgets.
fn accented(app: &mut App) {
    let session = app.active.expect("demo session");
    let view = Arc::make_mut(&mut app.model)
        .transcripts
        .get_mut(&session)
        .expect("demo transcript");
    for turn in &mut Arc::make_mut(view).turns {
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Block(block) = entry
                && let BlockState::Open(open) = &mut block.state
            {
                open.text.push_str(" é‑first");
            }
        }
    }
}

fn stream(app: &mut App, more: &str) {
    let session = app.active.expect("demo session");
    let view = Arc::make_mut(&mut app.model)
        .transcripts
        .get_mut(&session)
        .expect("demo transcript");
    for turn in &mut Arc::make_mut(view).turns {
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Block(block) = entry
                && let BlockState::Open(open) = &mut block.state
            {
                open.text.push_str(more);
            }
        }
    }
}

fn frame(harness: &mut Harness<'_>, app_pal: crate::theme::Pal, events: &[Event]) {
    let cursor = mouse::Cursor::Available(Point::new(600.0, 400.0));
    let mut all = events.to_vec();
    all.push(Event::Window(
        window::Event::RedrawRequested(Instant::now()),
    ));
    drop(harness.send(&all, cursor));
    let _pixmap = harness.draw(app_pal, cursor);
}

#[test]
fn unchanged_text_is_never_reshaped() {
    log::set_logger(&Shaping).expect("the only logger");
    log::set_max_level(log::LevelFilter::Trace);

    let mut state = UiState::default();
    state.settings.reduce_motion = true;
    let mut app = App::new(crate::demo::model().expect("demo"), state, true, None);
    accented(&mut app);
    let pal = context(iced::Size::new(1.0, 1.0), true, 1.0).pal;

    let mut harness = Harness::resume(
        app.view(),
        Harness::new(app.view(), WIDTH, HEIGHT).suspend(),
        WIDTH,
        HEIGHT,
    );
    frame(&mut harness, pal, &[]);
    frame(&mut harness, pal, &[]);
    assert!(!shaped().is_empty(), "the trace sees the first frame");

    for _ in 0..4 {
        frame(&mut harness, pal, &[]);
    }
    assert_eq!(shaped(), Vec::<String>::new(), "redraw");

    // The software renderer forgets `fill_text` outside the damage. Ours is held in widget
    // state; iced's editor placeholder is the one string left that it reshapes.
    let corner = iced::Rectangle::new(Point::ORIGIN, iced::Size::new(1.0, 1.0));
    for _ in 0..2 {
        let _pixmap = harness.draw_damaged(pal, mouse::Cursor::Unavailable, corner);
        frame(&mut harness, pal, &[]);
    }
    let placeholder = "Type a follow-up; it is sent when this finishes";
    for run in shaped() {
        let text = run.split_once(": '").map_or("", |(_, rest)| rest);
        assert!(
            placeholder.contains(text.trim_end_matches('\'')),
            "damage: {run}"
        );
    }

    for lines in [-3.0, -3.0, 3.0, 3.0] {
        let delta = mouse::ScrollDelta::Lines { x: 0.0, y: lines };
        let wheel = Event::Mouse(mouse::Event::WheelScrolled { delta });
        frame(&mut harness, pal, &[wheel]);
    }
    assert_eq!(shaped(), Vec::<String>::new(), "scroll");

    let kept = harness.suspend();
    drop(app.update(Message::Edit(Action::Edit(Edit::Insert('ü')))));
    let mut harness = Harness::resume(app.view(), kept, WIDTH, HEIGHT);
    frame(&mut harness, pal, &[]);
    let typed = shaped();
    assert!(
        typed.iter().all(|run| run.contains('ü')),
        "typing: {typed:#?}"
    );

    let kept = harness.suspend();
    stream(&mut app, " néw");
    let mut harness = Harness::resume(app.view(), kept, WIDTH, HEIGHT);
    frame(&mut harness, pal, &[]);
    let streamed = shaped();
    // The changed paragraph is shaped again; nothing outside it is.
    let changed = "Porting the palette next: the fuzzy matcher keeps its é‑first néw";
    assert!(!streamed.is_empty(), "streaming shapes the new text");
    for run in &streamed {
        let text = run.split_once(": '").map_or("", |(_, rest)| rest);
        assert!(
            changed.contains(text.trim_end_matches('\'')),
            "streaming: {run}"
        );
    }
}
