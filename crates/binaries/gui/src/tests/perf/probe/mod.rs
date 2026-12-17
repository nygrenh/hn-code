//! The root probe, the statistics and the slow log.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use iced::widget::Space;
use iced::{Element, Event, mouse, window};

use super::work::SMALL as SMALL_SPEC;
use super::{Rig, WIDTH, context};
use crate::app::Message;
use crate::perf::{Budgets, FrameStats, Heartbeat, PerfMsg, Phase, SlowLog, probe};
use crate::tests::render::harness::Harness;

fn redraw(at: Instant) -> Event {
    Event::Window(window::Event::RedrawRequested(at))
}

#[test]
fn samples_are_published_in_one_batch_per_second() {
    let root: Element<'_, Message> = Space::new().into();
    let root = probe(
        root,
        Duration::from_millis(1),
        0,
        Budgets::default(),
        Heartbeat::default(),
        None,
    );
    let mut harness = Harness::new(root, 200, 100);
    let start = Instant::now();
    let frames: Vec<_> = (0..150)
        .map(|n| redraw(start + Duration::from_millis(16) * n))
        .collect();
    let messages = harness.send(&frames, mouse::Cursor::Unavailable);
    // 2.4 s of frames.
    assert_eq!(messages.len(), 2, "{messages:?}");
    let Some(Message::Perf(PerfMsg::Frames(samples))) = messages.first() else {
        panic!("a batch: {messages:?}");
    };
    for phase in [Phase::View, Phase::Layout, Phase::Rebuild, Phase::Event] {
        assert!(
            samples.iter().any(|sample| sample.phase == phase),
            "{phase:?}"
        );
    }
}

#[test]
fn a_batch_is_absorbed_without_a_save_or_reconcile() {
    let mut rig = Rig::new(SMALL_SPEC);
    let samples = vec![crate::perf::Sample {
        phase: Phase::Draw,
        took: Duration::from_millis(2),
        at: Instant::now(),
    }];
    let task = rig
        .app
        .timed_update(Message::Perf(PerfMsg::Frames(samples)));
    assert_eq!(task.units(), 0);
    let stats = rig.app.perf.stats();
    assert_eq!(stats.summary(Phase::Draw).map(|s| s.count), Some(1));
    assert_eq!(stats.summary(Phase::Update), None);
}

#[test]
fn the_probe_changes_no_pixel() {
    let rig = Rig::new(SMALL_SPEC);
    let pal = context(iced::Size::new(1.0, 1.0), true, 1.0).pal;
    let draw = |root| {
        let mut harness = Harness::new(root, WIDTH, super::HEIGHT);
        drop(harness.send(&[redraw(Instant::now())], mouse::Cursor::Unavailable));
        harness.draw(pal, mouse::Cursor::Unavailable)
    };
    let plain = draw(rig.app.view());
    let probed = draw(rig.app.timed_view());
    assert!(plain.data() == probed.data());
}

#[test]
fn percentiles_cover_only_the_window() {
    let mut stats = FrameStats::new(100);
    for ms in 0..200 {
        stats.record(Phase::Update, Duration::from_millis(ms));
    }
    let summary = stats.summary(Phase::Update).expect("samples");
    assert_eq!(summary.count, 100);
    assert_eq!(summary.p50, Duration::from_millis(149));
    assert_eq!(summary.p95, Duration::from_millis(194));
    assert_eq!(summary.max, Duration::from_millis(199));
}

#[test]
fn slow_phases_are_logged_once_per_interval() {
    let mut log = SlowLog::default();
    let (budgets, start) = (Budgets::default(), Instant::now());
    let slow = Duration::from_millis(50);
    let mut at = |ms, took| {
        let now = start + Duration::from_millis(ms);
        log.observe(Phase::Event, took, budgets, 0, now)
    };
    assert_eq!(at(0, Duration::from_millis(1)), None);
    assert_eq!(at(1, slow), Some(0));
    assert_eq!(at(2, slow), None);
    assert_eq!(at(3, slow), None);
    assert_eq!(at(1_001, slow), Some(2));
}
