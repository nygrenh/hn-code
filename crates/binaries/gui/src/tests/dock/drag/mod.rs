//! The drag state machine.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use iced::Point;

use crate::dock::Zone;
use crate::dock::drag::{Ctx, Decision, Drag, Effect, Input, Motion, Time, decide};
use crate::dock::fit::FitOptions;
use crate::dock::params::Params;
use crate::dock::target::{Hit, Target};

use super::{SIZE, all, p, sample, shown};

/// Fixed 90ms dwell, no speed gating: scripted jumps would otherwise read as fast sweeps.
const P: Params = Params {
    dwell_min: Duration::from_millis(90),
    dwell_max: Duration::from_millis(90),
    outer_dwell: Duration::from_millis(90),
    fast_speed: f32::INFINITY,
    ..Params::DEFAULT
};
/// Pane 2 (bottom right) starts at (700, 410); its home slot is x 604..1200, y 404..800.
const START: Point = Point { x: 700.0, y: 410.0 };
/// Below the centre of pane 0: Pane { to: 0, zone: Bottom }.
const ZONE_A: Point = Point { x: 298.0, y: 700.0 };
/// Centre of pane 1: a swap.
const ZONE_B: Point = Point { x: 902.0, y: 198.0 };

fn a() -> Target {
    Target::Pane {
        to: p(0),
        zone: Zone::Bottom,
    }
}

fn ms(n: u64) -> Time {
    Duration::from_millis(n)
}

fn run_with_from(params: &Params, start: Drag, script: &[Input]) -> (Drag, Vec<Effect>) {
    let tree = sample();
    let cx = Ctx {
        tree: &tree,
        options: FitOptions::for_dock(all(), 8.0, params),
        size: SIZE,
        params,
    };
    let (mut d, mut fx) = (start, Vec::new());
    for input in script {
        let (n, more) = d.step(*input, &cx);
        d = n;
        fx.extend(more);
    }
    (d, fx)
}

fn run_with(params: &Params, script: &[Input]) -> (Drag, Vec<Effect>) {
    run_with_from(params, Drag::Idle, script)
}

fn run(script: &[Input]) -> (Drag, Vec<Effect>) {
    run_with(&P, script)
}

fn mv(t: u64, at: Point) -> Input {
    Input::Move(at, ms(t))
}

fn tick(t: u64) -> Input {
    Input::Tick(ms(t))
}

fn policy(fx: &[Effect]) -> Vec<Effect> {
    fx.iter()
        .copied()
        .filter(|e| !matches!(e, Effect::Redraw | Effect::Capture))
        .collect()
}

/// Press and lift far enough to be dragging, then the given steps.
fn dragging(rest: Vec<Input>) -> Vec<Input> {
    let mut s = vec![
        Input::Press(p(2), START),
        mv(0, Point::new(START.x + 8.0, START.y)),
    ];
    s.extend(rest);
    s
}

#[test]
fn press_then_small_move_stays_pressed() {
    let (d, fx) = run(&[
        Input::Press(p(2), START),
        mv(0, Point::new(START.x + 3.0, START.y)),
    ]);
    assert!(matches!(d, Drag::Pressed { .. }));
    assert!(fx.is_empty());
    let (d, _) = run(&[Input::Press(p(2), START), Input::Release]);
    assert!(matches!(d, Drag::Idle));
}

#[test]
fn single_visible_pane_cannot_drag() {
    let tree = sample();
    let one = shown([false, false, true, false, false, false]);
    let cx = Ctx {
        tree: &tree,
        options: FitOptions::for_dock(one, 8.0, &P),
        size: SIZE,
        params: &P,
    };
    let (d, _) = Drag::Idle.step(Input::Press(p(2), START), &cx);
    let (d, _) = d.step(mv(0, ZONE_A), &cx);
    assert!(matches!(d, Drag::Pressed { .. }));
}

#[test]
fn grab_in_an_outer_band_does_not_dock_until_it_has_left() {
    let top = Target::Outer(Zone::Top);
    let p0 = Point::new(100.0, 10.0);
    let script = [
        Input::Press(p(0), p0),
        mv(0, Point::new(130.0, 30.0)),
        mv(10, Point::new(140.0, 20.0)),
        tick(500),
        tick(900),
    ];
    let (d, fx) = run(&script);
    assert!(policy(&fx).is_empty() && d.target().is_none());
    let s = |extra: &[Input]| {
        let mut v = vec![
            Input::Press(p(0), p0),
            mv(0, Point::new(130.0, 30.0)),
            mv(10, Point::new(130.0, 100.0)),
            mv(20, Point::new(130.0, 30.0)),
        ];
        v.extend_from_slice(extra);
        v
    };
    let (d, fx) = run(&s(&[tick(100)]));
    assert!(policy(&fx).is_empty() && d.target().is_none());
    let (d, _) = run(&s(&[tick(100), tick(120)]));
    assert_eq!(d.target(), Some(top));
}

#[test]
fn outer_targets_wait_longer() {
    let slow = Params {
        outer_dwell: Duration::from_millis(300),
        ..P
    };
    let s = |last| {
        dragging(vec![
            mv(100, Point::new(600.0, 100.0)),
            mv(110, Point::new(600.0, 20.0)),
            tick(250),
            tick(last),
        ])
    };
    assert!(run_with(&slow, &s(380)).0.target().is_none());
    assert_eq!(
        run_with(&slow, &s(420)).0.target(),
        Some(Target::Outer(Zone::Top))
    );
}

#[test]
fn snap_delay_is_honoured() {
    let (d, fx) = run(&dragging(vec![mv(100, ZONE_A), tick(189)]));
    assert!(policy(&fx).is_empty());
    assert_eq!(d.pending(), Some(a()));
    let (d, fx) = run(&dragging(vec![mv(100, ZONE_A), tick(189), tick(190)]));
    assert_eq!(policy(&fx), vec![Effect::Preview(Some(a()))]);
    assert_eq!(d.target(), Some(a()));
}

#[test]
fn snap_delay_resets_when_pointer_moves_away() {
    let away = Point::new(1300.0, 100.0);
    let (d, fx) = run(&dragging(vec![
        mv(100, ZONE_A),
        mv(150, away),
        mv(160, ZONE_A),
        tick(249),
    ]));
    assert!(policy(&fx).is_empty() && d.target().is_none());
    let (d, _) = run(&dragging(vec![
        mv(100, ZONE_A),
        mv(150, away),
        mv(160, ZONE_A),
        tick(250),
    ]));
    assert_eq!(d.target(), Some(a()));
}

#[test]
fn release_in_pending_zone_drops() {
    let (d, fx) = run(&dragging(vec![mv(100, ZONE_A), Input::Release]));
    let drop = Effect::Drop {
        src: p(2),
        target: a(),
    };
    assert_eq!(policy(&fx), vec![Effect::Preview(Some(a())), drop]);
    assert!(matches!(d, Drag::Settling { dropped: true, .. }));
}

#[test]
fn release_while_floating_settles_home() {
    let (d, fx) = run(&dragging(vec![
        mv(100, Point::new(1300.0, 100.0)),
        Input::Release,
    ]));
    assert_eq!(policy(&fx), vec![Effect::Retarget]);
    assert!(matches!(d, Drag::Settling { dropped: false, .. }));
}

#[test]
fn leaving_far_lifts_off_immediately() {
    let (d, fx) = run(&dragging(vec![
        mv(100, ZONE_A),
        tick(200),
        mv(210, Point::new(1300.0, 100.0)),
    ]));
    assert_eq!(
        policy(&fx),
        vec![Effect::Preview(Some(a())), Effect::Preview(None)]
    );
    assert!(matches!(d, Drag::Floating { .. }));
}

#[test]
fn repeated_inputs_are_idempotent() {
    let s = dragging(vec![
        mv(100, ZONE_A),
        mv(100, ZONE_A),
        tick(100),
        tick(200),
        tick(200),
        mv(200, ZONE_A),
        tick(300),
        tick(300),
    ]);
    assert_eq!(policy(&run(&s).1), vec![Effect::Preview(Some(a()))]);
}

#[test]
fn cancel_and_layout_change_never_drop() {
    for end in [Input::Cancel, Input::LayoutChanged] {
        for snapped in [false, true] {
            let mut s = dragging(vec![mv(100, ZONE_A)]);
            if snapped {
                s.push(tick(200));
            }
            let (d, _) = run(&s);
            let (d, fx) = run_with_from(&P, d, &[end]);
            assert!(!fx.iter().any(|e| matches!(e, Effect::Drop { .. })));
            assert!(fx.contains(&Effect::Retarget));
            assert_eq!(fx.contains(&Effect::Preview(None)), snapped);
            assert!(matches!(d, Drag::Settling { dropped: false, .. }));
            // A release after the cancel is inert.
            let (d, fx) = run_with_from(&P, d, &[Input::Release]);
            assert!(fx.is_empty() && matches!(d, Drag::Settling { .. }));
        }
    }
    let (d, fx) = run(&[Input::Press(p(2), START), Input::Cancel]);
    assert!(matches!(d, Drag::Idle) && fx.is_empty());
}

#[test]
fn retargeting_between_zones_waits_for_the_new_one() {
    let (d, _) = run(&dragging(vec![
        mv(100, ZONE_A),
        tick(200),
        mv(300, ZONE_B),
        tick(380),
    ]));
    assert_eq!(d.target(), Some(a()));
    let b = Target::Pane {
        to: p(1),
        zone: Zone::Center,
    };
    let (d, fx) = run(&dragging(vec![
        mv(100, ZONE_A),
        tick(200),
        mv(300, ZONE_B),
        tick(390),
    ]));
    assert_eq!(
        policy(&fx),
        vec![Effect::Preview(Some(a())), Effect::Preview(Some(b))]
    );
    assert_eq!(d.target(), Some(b));
}

#[test]
fn decide_is_the_only_hysteresis() {
    let near = P.break_away;
    let other = Target::Pane {
        to: p(1),
        zone: Zone::Center,
    };
    for none in [Hit::Free, Hit::Gap] {
        assert_eq!(decide(Some(a()), none, near, &P), Decision::Keep);
        assert_eq!(decide(Some(a()), none, near + 0.1, &P), Decision::Lift);
        assert_eq!(decide(None, none, f32::INFINITY, &P), Decision::Keep);
    }
    assert_eq!(
        decide(None, Hit::Target(a()), f32::INFINITY, &P),
        Decision::Want(a())
    );
    assert_eq!(
        decide(Some(a()), Hit::Target(a()), 100.0, &P),
        Decision::Keep
    );
    assert_eq!(
        decide(Some(a()), Hit::Target(other), P.hold, &P),
        Decision::Keep
    );
    assert_eq!(
        decide(Some(a()), Hit::Target(other), P.hold + 0.1, &P),
        Decision::Want(other)
    );
}

#[test]
fn dwell_shrinks_as_the_pointer_slows() {
    let prm = Params::DEFAULT;
    assert_eq!(Motion::with_speed(0.0).dwell(&prm), Some(prm.dwell_min));
    assert_eq!(
        Motion::with_speed(prm.slow_speed).dwell(&prm),
        Some(prm.dwell_min)
    );
    assert_eq!(Motion::with_speed(prm.fast_speed).dwell(&prm), None);
    let mid = Motion::with_speed(f32::midpoint(prm.slow_speed, prm.fast_speed))
        .dwell(&prm)
        .unwrap();
    assert!(mid > prm.dwell_min && mid < prm.dwell_max);
}

#[test]
fn speed_decays_when_the_pointer_stops() {
    let mut m = Motion::new(Point::ORIGIN, ms(0));
    m.update(Point::new(100.0, 0.0), ms(50));
    assert!(m.speed > 500.0);
    for t in 1..=20 {
        m.update(Point::new(100.0, 0.0), ms(50 + t * 16));
    }
    assert!(m.speed < Params::DEFAULT.slow_speed);
}

fn fast_sweep() -> Vec<Input> {
    (0..10_u8)
        .map(|i| {
            mv(
                10 * u64::from(i) + 10,
                Point::new(ZONE_A.x - 270.0 + 30.0 * f32::from(i), ZONE_A.y),
            )
        })
        .collect()
}

#[test]
fn fast_sweep_across_a_zone_does_not_snap() {
    let (d, fx) = run_with(&Params::DEFAULT, &dragging(fast_sweep()));
    assert!(
        policy(&fx)
            .iter()
            .all(|e| !matches!(e, Effect::Preview(Some(_))))
    );
    assert!(d.target().is_none());
}

#[test]
fn stopping_in_a_zone_snaps_quickly() {
    let mut s = fast_sweep();
    s.extend([tick(300), tick(340), tick(380), tick(420), tick(460)]);
    assert!(
        run_with(&Params::DEFAULT, &dragging(s))
            .0
            .target()
            .is_some()
    );
}
