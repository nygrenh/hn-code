//! Turning effects down while slow, and back up.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use super::work::SMALL as SMALL_SPEC;
use super::{Rig, WIDTH};
use crate::app::SLOW_NOTE;
use crate::perf::{Budgets, Degrade, PerfMsg, Phase, Sample};

const SLOW: Duration = Duration::from_millis(40);
const FAST: Duration = Duration::from_millis(1);

/// `count` samples in the given second after `start`.
fn second(start: Instant, at: u64, phase: Phase, took: Duration, count: usize) -> Vec<Sample> {
    let at = start + Duration::from_millis(at * 1_000 + 500);
    vec![Sample { phase, took, at }; count]
}

/// Feeds `samples` of one second, judged just after it.
fn feed(degrade: &mut Degrade, start: Instant, at: u64, samples: &[Sample]) {
    let now = start + Duration::from_millis(at * 1_000 + 900);
    degrade.observe(samples, Budgets::default(), now);
}

/// Slow seconds `from..to`.
fn slow(degrade: &mut Degrade, start: Instant, from: u64, to: u64) {
    for at in from..to {
        feed(
            degrade,
            start,
            at,
            &second(start, at, Phase::Rebuild, SLOW, 3),
        );
    }
}

fn reduced_after_slow(start: Instant) -> Degrade {
    let mut degrade = Degrade::new(start);
    slow(&mut degrade, start, 10, 15);
    assert!(degrade.reduced());
    degrade
}

#[test]
fn only_sustained_slowness_turns_effects_down() {
    let start = Instant::now();
    let mut degrade = Degrade::new(start);
    slow(&mut degrade, start, 10, 14);
    assert!(!degrade.reduced());
    slow(&mut degrade, start, 14, 15);
    assert!(degrade.reduced());
}

#[test]
fn one_slow_action_or_scattered_hitches_change_nothing() {
    let start = Instant::now();
    let mut degrade = Degrade::new(start);
    let mut action = second(start, 10, Phase::Rebuild, Duration::from_secs(3), 4);
    action.extend(second(start, 10, Phase::Draw, SLOW, 4));
    feed(&mut degrade, start, 10, &action);
    // One hitch a second, and two slow samples among many fast ones.
    for at in 11..30 {
        feed(
            &mut degrade,
            start,
            at,
            &second(start, at, Phase::Event, SLOW, 1),
        );
        let mut busy = second(start, at, Phase::Draw, FAST, 60);
        busy.extend(second(start, at, Phase::Draw, SLOW, 2));
        feed(&mut degrade, start, at, &busy);
    }
    assert!(!degrade.reduced());
}

#[test]
fn startup_and_suspended_frames_are_not_judged() {
    let start = Instant::now();
    let mut degrade = Degrade::new(start);
    slow(&mut degrade, start, 0, 5);
    for at in 10..20 {
        let gap = Duration::from_secs(1);
        feed(
            &mut degrade,
            start,
            at,
            &second(start, at, Phase::Interval, gap, 5),
        );
    }
    assert!(!degrade.reduced());
}

#[test]
fn slow_samples_that_arrive_late_are_not_judged() {
    let start = Instant::now();
    let mut degrade = Degrade::new(start);
    let held: Vec<_> = (10..20)
        .flat_map(|at| second(start, at, Phase::Rebuild, SLOW, 3))
        .collect();
    feed(&mut degrade, start, 300, &held);
    assert!(!degrade.reduced());
}

#[test]
fn an_idle_window_recovers() {
    let start = Instant::now();
    let mut degrade = reduced_after_slow(start);
    feed(&mut degrade, start, 25, &[]);
    assert!(degrade.reduced(), "hysteresis");
    feed(&mut degrade, start, 35, &[]);
    assert!(!degrade.reduced());
}

#[test]
fn rechecks_redraws_do_not_keep_effects_down() {
    let start = Instant::now();
    let mut degrade = reduced_after_slow(start);
    for at in [24, 34] {
        feed(
            &mut degrade,
            start,
            at,
            &second(start, at, Phase::Event, SLOW, 3),
        );
    }
    feed(&mut degrade, start, 44, &[]);
    assert!(!degrade.reduced());
}

#[test]
fn effects_stay_down_while_it_stays_slow() {
    let start = Instant::now();
    let mut degrade = reduced_after_slow(start);
    for at in (15..80).step_by(5) {
        slow(&mut degrade, start, at, at + 1);
        assert!(degrade.reduced(), "{at}");
    }
}

#[test]
fn the_app_says_so_and_takes_it_back() {
    let mut rig = Rig::new(SMALL_SPEC);
    rig.app.appearance = crate::app::Appearance::new(crate::settings::Settings::default(), true);
    let noted = |rig: &mut Rig| {
        rig.show(WIDTH, |harness| {
            harness.measure().text().any(|text| text == SLOW_NOTE)
        })
    };
    assert!(!noted(&mut rig));
    let start = Instant::now();
    for at in 10..15 {
        let samples = second(start, at, Phase::Rebuild, SLOW, 3);
        let now = start + Duration::from_millis(at * 1_000 + 900);
        drop(rig.app.absorb_perf(PerfMsg::Frames(samples), now));
    }
    assert!(rig.app.perf.reduced());
    assert!(rig.app.look().reduce);
    assert!(noted(&mut rig));
    assert!(!rig.app.appearance.settings().reduce_motion);
    drop(
        rig.app
            .absorb_perf(PerfMsg::Recheck, start + Duration::from_secs(60)),
    );
    assert!(!rig.app.look().reduce);
    assert!(!noted(&mut rig));
}
