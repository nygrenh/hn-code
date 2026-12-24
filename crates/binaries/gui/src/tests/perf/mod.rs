//! Work counters and timings over the stress session.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{BlockState, TranscriptEntry};
use iced::{Event, Point, mouse, window};

use super::render::harness::{Harness, context};
use super::shaping::{self, shaped};
use crate::app::{App, Message};
use crate::demo::{Spec, stress};
use crate::live::prepare::Preparer;
use crate::perf::Counters;
use crate::persist::UiState;

mod bench;
mod change;
mod degrade;
mod gather;
mod keys;
mod probe;
mod switch;
mod watchdog;
mod windowed;
mod work;

const WIDTH: u16 = 1100;
const HEIGHT: u16 = 760;

/// What a stretch of work did.
#[derive(Debug)]
struct Work {
    counts: Counters,
    /// Runs cosmic-text shaped.
    shaped: Vec<String>,
}

fn measured<T>(work: impl FnOnce() -> T) -> (T, Work) {
    drop(shaped());
    let before = Counters::now();
    let out = work();
    let done = Work {
        counts: Counters::now().since(before),
        shaped: shaped(),
    };
    (out, done)
}

/// The app over a stress session, keeping widget state between views as a window does.
struct Rig {
    app: App,
    /// Stands in for the feed's, which prepares every published model.
    preparer: Preparer,
    kept: Option<(iced_runtime::user_interface::Cache, iced::Renderer)>,
}

impl Rig {
    fn new(spec: Spec) -> Self {
        shaping::trace();
        let mut state = UiState::default();
        state.settings.reduce_motion = true;
        let model = stress(spec).expect("stress model");
        let mut preparer = Preparer::default();
        preparer.prepare(&model);
        let mut app = App::new(model, state, true, None);
        crate::demo::show_sample(&mut app);
        Self {
            app,
            preparer,
            kept: None,
        }
    }

    fn update(&mut self, message: Message) {
        drop(self.app.update(message));
    }

    /// Runs `frames` on a tree freshly built from the app, at `width`.
    fn show<T>(&mut self, width: u16, frames: impl FnOnce(&mut Harness<'_>) -> T) -> T {
        let root = self.app.view();
        let mut harness = match self.kept.take() {
            Some(kept) => Harness::resume(root, kept, width, HEIGHT),
            None => Harness::new(root, width, HEIGHT),
        };
        let out = frames(&mut harness);
        self.kept = Some(harness.suspend());
        out
    }

    /// One rebuild and two frames: the second lets widgets settle.
    fn rebuild(&mut self, width: u16) -> Work {
        measured(|| {
            self.show(width, |harness| {
                frame(harness, &[]);
                frame(harness, &[]);
            });
        })
        .1
    }

    /// Appends to the open block and prepares the result, as a streamed delta does.
    fn stream(&mut self, more: &str) {
        self.append(more);
        let model = Arc::make_mut(&mut self.app.model);
        model.prepared = self.preparer.prepare(model);
    }

    /// Appends to the open block of the model alone, leaving its preparation stale.
    fn append(&mut self, more: &str) {
        let session = self.app.active.expect("stress session");
        let view = Arc::make_mut(&mut self.app.model)
            .transcripts
            .get_mut(&session)
            .expect("stress transcript");
        let turn = Arc::make_mut(view).turns.last_mut().expect("a turn");
        for entry in &mut Arc::make_mut(turn).entries {
            if let TranscriptEntry::Block(block) = entry
                && let BlockState::Open(open) = &mut block.state
            {
                open.text.push_str(more);
            }
        }
    }
}

fn cursor() -> mouse::Cursor {
    mouse::Cursor::Available(Point::new(600.0, 400.0))
}

/// Delivers `events` and a redraw, then draws; returns the messages sent.
fn frame(harness: &mut Harness<'_>, events: &[Event]) -> Vec<Message> {
    let pal = context(iced::Size::new(1.0, 1.0), true, 1.0).pal;
    let mut all = events.to_vec();
    all.push(Event::Window(window::Event::RedrawRequested(
        std::time::Instant::now(),
    )));
    let messages = harness.send(&all, cursor());
    let _pixmap = harness.draw(pal, cursor());
    messages
}
