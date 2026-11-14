//! Spring animation of pane rectangles. Springs follow targets; they never feed back into policy.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::{Point, Rectangle, Size, Vector};

use super::drag::Time;
use super::pane::{Pane, Panes};

/// Spring stiffness (rad/s); critically damped, so it settles in ~250ms without overshoot.
const OMEGA: f32 = 21.0;
/// Longest step integrated at once.
const MAX_DT: f32 = 0.05;
/// Cap on velocity carried into a retarget, px/s.
const MAX_MOMENTUM: f32 = 1000.0;

/// Current rectangles and their velocities as `[x, y, w, h]`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Springs {
    pub(crate) cur: Panes<Rectangle>,
    pub(crate) vel: Panes<[f32; 4]>,
}

/// Critically damped spring step, exact for any `dt`.
pub(crate) fn spring(x: &mut f32, v: &mut f32, target: f32, dt: f32) {
    spring_with(x, v, target, dt, OMEGA);
}

/// `spring` with its own stiffness (rad/s).
pub(crate) fn spring_with(x: &mut f32, v: &mut f32, target: f32, dt: f32, omega: f32) {
    let d = *x - target;
    let t = *v + omega * d;
    let e = (-omega * dt).exp();
    *x = target + (d + t * dt) * e;
    *v = (*v - omega * t * dt) * e;
}

/// Seconds since the last tick, capped; a nominal frame on the first.
pub(crate) fn dt(last: Option<Time>, now: Time) -> f32 {
    last.map_or(1.0 / 60.0, |t| now.saturating_sub(t).as_secs_f32())
        .min(MAX_DT)
}

const fn parts(r: Rectangle) -> [f32; 4] {
    [r.x, r.y, r.width, r.height]
}

fn rect_of([x, y, w, h]: [f32; 4]) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(w.max(0.0), h.max(0.0)))
}

/// Advances every spring toward `targets`; `pinned` is a pane held at a given rectangle
/// (the floating pane). Returns whether anything is still moving.
pub(crate) fn tick(
    sp: &mut Springs,
    targets: &Panes<Rectangle>,
    pinned: Option<(Pane, Rectangle)>,
    dt: f32,
) -> bool {
    let mut moving = false;
    for k in Pane::ALL {
        if let Some((_, r)) = pinned.filter(|(p, _)| *p == k) {
            sp.cur[k] = r;
            sp.vel[k] = [0.0; 4];
            continue;
        }
        let (mut cur, target) = (parts(sp.cur[k]), parts(targets[k]));
        for ((x, v), t) in cur.iter_mut().zip(sp.vel[k].iter_mut()).zip(target) {
            spring(x, v, t, dt);
        }
        let settled = cur
            .iter()
            .zip(target)
            .zip(sp.vel[k])
            .all(|((c, t), v)| (c - t).abs() < 0.2 && v.abs() < 2.0);
        if settled {
            cur = target;
            sp.vel[k] = [0.0; 4];
        } else {
            moving = true;
        }
        sp.cur[k] = rect_of(cur);
    }
    moving
}

/// Velocity worth keeping when a pane heads for `target`: only the part carrying it there.
pub(crate) fn momentum(cur: Rectangle, v: Vector, target: Rectangle) -> [f32; 4] {
    let toward = |v: f32, d: f32| {
        if v * d > 0.0 {
            v.clamp(-MAX_MOMENTUM, MAX_MOMENTUM)
        } else {
            0.0
        }
    };
    [
        toward(v.x, target.x - cur.x),
        toward(v.y, target.y - cur.y),
        0.0,
        0.0,
    ]
}

/// Whether the targets differ from those a layout pass was built for.
pub(crate) fn needs_layout(a: &Panes<Rectangle>, b: &Panes<Rectangle>) -> bool {
    Pane::ALL.into_iter().any(|k| {
        parts(a[k])
            .iter()
            .zip(parts(b[k]))
            .any(|(x, y)| (x - y).abs() > 0.5)
    })
}
