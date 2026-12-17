//! Headless timings of the full stress session; release only, so ignored by default.
//! `cargo test --release -p hn-code-gui perf::bench -- --ignored --nocapture`
#![expect(unused_imports, reason = "convention prelude import")]
#![expect(clippy::use_debug, reason = "prints the timing report")]
use crate::prelude::*;

use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::widget::text_editor::{Action, Edit};
use iced::{Event, mouse, window};

use super::{HEIGHT, WIDTH, context, cursor};
use crate::app::{App, Message};
use crate::demo::{Spec, stress};
use crate::live::prepare::Preparer;
use crate::model::Model;
use crate::perf::{FrameStats, Phase};
use crate::persist::UiState;
use crate::tests::render::harness::Harness;

/// Headroom over the budgets before the ceiling test fails.
const CEILING: u32 = 10;
const SAMPLES: usize = 40;

struct Timings {
    open: Duration,
    stats: FrameStats,
    /// Keystroke: update, view, layout and draw.
    key: FrameStats,
}

fn timed<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let started = Instant::now();
    let out = work();
    (out, started.elapsed())
}

/// Makes the whole history one turn, which windowing by turns cannot narrow.
fn merge(model: &mut Model) {
    let view = model.transcripts.values_mut().next().expect("transcript");
    let view = Arc::make_mut(view);
    let entries = view.turns.iter().flat_map(|turn| turn.entries.clone());
    let entries = entries.collect();
    let mut last = view.turns.pop().expect("a turn");
    Arc::make_mut(&mut last).entries = entries;
    view.active_path = vec![last.id];
    view.turns = vec![last];
    model.prepared = Preparer::default().prepare(model);
}

/// Types `SAMPLES` characters into the composer of a freshly opened session.
fn run(spec: Spec, one_turn: bool) -> Timings {
    let mut state = UiState::default();
    state.settings.reduce_motion = true;
    let mut model = stress(spec).expect("stress model");
    if one_turn {
        merge(&mut model);
    }
    let mut app = App::new(model, state, true, None);
    let pal = context(iced::Size::new(1.0, 1.0), true, 1.0).pal;
    let mut stats = FrameStats::new(SAMPLES);
    let mut key = FrameStats::new(SAMPLES);

    // Fonts are installed outside the timed first frame.
    drop(Harness::new(iced::widget::Space::new(), WIDTH, HEIGHT));
    let (kept, open) = timed(|| {
        let mut harness = Harness::new(app.view(), WIDTH, HEIGHT);
        harness.record_frame(pal, cursor());
        harness.suspend()
    });

    let mut kept = Some(kept);
    for _ in 0..SAMPLES {
        let message = Message::Edit(Action::Edit(Edit::Insert('é')));
        let (_task, update) = timed(|| app.update(message));
        let (root, view) = timed(|| app.view());
        let cache = kept.take().expect("kept tree");
        let (mut harness, layout) = timed(|| Harness::resume(root, cache, WIDTH, HEIGHT));
        let moved = Event::Mouse(mouse::Event::CursorMoved {
            position: iced::Point::new(600.0, 400.0),
        });
        let (_messages, event) = timed(|| harness.send(&[moved], cursor()));
        let ((), draw) = timed(|| harness.record_frame(pal, cursor()));
        kept = Some(harness.suspend());
        for (phase, took) in [
            (Phase::Update, update),
            (Phase::View, view),
            (Phase::Layout, layout),
            (Phase::Rebuild, view + layout),
            (Phase::Event, event),
            (Phase::Draw, draw),
        ] {
            stats.record(phase, took);
        }
        key.record(Phase::Update, update + view + layout + draw);
    }
    Timings { open, stats, key }
}

fn p95(stats: &FrameStats, phase: Phase) -> Duration {
    stats.summary(phase).expect("samples").p95
}

#[test]
#[ignore = "timing report, run in release"]
fn report() {
    let turns = [(10, false), (100, false), (1_000, false)];
    let giants = [(10, true), (30, true), (100, true)];
    for (turns, one_turn) in turns.into_iter().chain(giants) {
        let spec = Spec {
            turns,
            ..Spec::default()
        };
        let timings = run(spec, one_turn);
        let shape = if one_turn { " in one turn" } else { "" };
        println!("turns {turns}{shape}: open {:?}", timings.open);
        for (phase, s) in timings.stats.summaries() {
            println!(
                "  {phase:?}: p50 {:?} p95 {:?} max {:?}",
                s.p50, s.p95, s.max
            );
        }
        let key = timings.key.summary(Phase::Update).expect("samples");
        println!("  keystroke: p50 {:?} p95 {:?}", key.p50, key.p95);
    }
}

#[test]
#[ignore = "timing ceiling, run in release"]
fn the_stress_session_stays_under_ten_times_its_budgets() {
    let timings = run(Spec::default(), false);
    let ms = Duration::from_millis;
    let found = [
        ("open", timings.open, ms(50)),
        ("keystroke", p95(&timings.key, Phase::Update), ms(4)),
        ("rebuild", p95(&timings.stats, Phase::Rebuild), ms(4)),
        ("event", p95(&timings.stats, Phase::Event), ms(1)),
    ];
    let over: Vec<_> = found
        .iter()
        .filter(|(_, took, budget)| *took > *budget * CEILING)
        .collect();
    assert!(over.is_empty(), "{over:?}");
}
