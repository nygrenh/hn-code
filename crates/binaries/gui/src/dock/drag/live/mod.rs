//! A lifted pane following the pointer: hysteresis, dwell and release.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

use iced::{Point, Vector};

use super::super::geom::outer_band;
use super::super::params::Params;
use super::super::target::{Edges, Frozen, Hit, Target, dist, resolve_with};
use super::super::tree::Zone;
use super::{Drag, Effect, Time};

/// A snap target waiting out the delay, and since when.
pub(crate) type Candidate = Option<(Target, Time)>;

/// Smoothed pointer speed, so snapping can tell a sweep from a settle.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Motion {
    last: Point,
    at: Time,
    /// px/s.
    pub(crate) speed: f32,
}

impl Motion {
    /// At rest at `at`.
    pub(crate) const fn new(at: Point, now: Time) -> Self {
        Self {
            last: at,
            at: now,
            speed: 0.0,
        }
    }

    /// At the origin with a given speed.
    #[cfg(test)]
    pub(crate) const fn with_speed(speed: f32) -> Self {
        Self {
            last: Point::ORIGIN,
            at: Time::ZERO,
            speed,
        }
    }

    /// Folds in a pointer sample.
    pub(crate) fn update(&mut self, at: Point, now: Time) {
        let dt = now.saturating_sub(self.at).as_secs_f32();
        if dt < 0.002 {
            return;
        }
        let inst = at.distance(self.last) / dt;
        self.speed += (inst - self.speed) * (1.0 - (-dt / 0.05).exp());
        self.last = at;
        self.at = now;
    }

    /// How long a target must hold at this speed; `None` while moving too fast to be aiming.
    pub(crate) fn dwell(&self, p: &Params) -> Option<Duration> {
        if self.speed >= p.fast_speed {
            return None;
        }
        let t = ((self.speed - p.slow_speed) / (p.fast_speed - p.slow_speed)).clamp(0.0, 1.0);
        let t = t * t * (3.0 - 2.0 * t);
        Some(p.dwell_min + p.dwell_max.saturating_sub(p.dwell_min).mul_f32(t))
    }
}

/// What to do with the held target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Decision {
    Keep,
    Lift,
    Want(Target),
}

/// Hysteresis for the held target `prev` given what the pointer is over.
/// `dist_prev` is the pointer's distance from `prev`'s area.
pub(crate) fn decide(prev: Option<Target>, hit: Hit, dist_prev: f32, p: &Params) -> Decision {
    match hit {
        Hit::Target(t) if Some(t) == prev => Decision::Keep,
        // Another zone takes over once the pointer is clearly in it, not merely near the held one.
        Hit::Target(_) if prev.is_some() && dist_prev <= p.hold => Decision::Keep,
        Hit::Target(t) => Decision::Want(t),
        Hit::Free | Hit::Gap if prev.is_some() && dist_prev > p.break_away => Decision::Lift,
        Hit::Free | Hit::Gap => Decision::Keep,
    }
}

/// Floating and snapped share their logic.
pub(super) struct Live {
    pub(super) f: Box<Frozen>,
    pub(super) grab: Vector,
    pub(super) at: Point,
    pub(super) off: Edges,
    pub(super) cand: Candidate,
    pub(super) mo: Motion,
    pub(super) target: Option<Target>,
}

impl Live {
    pub(super) fn into_drag(self) -> Drag {
        let Self {
            f,
            grab,
            at,
            off,
            cand,
            mo,
            target,
        } = self;
        match target {
            Some(target) => Drag::Snapped {
                f,
                grab,
                at,
                off,
                target,
                cand,
                mo,
            },
            None => Drag::Floating {
                f,
                grab,
                at,
                off,
                cand,
                mo,
            },
        }
    }

    fn lift(&mut self, fx: &mut Vec<Effect>) {
        self.target = None;
        self.cand = None;
        fx.push(Effect::Preview(None));
    }

    pub(super) fn track(mut self, at: Point, now: Time) -> (Drag, Vec<Effect>) {
        self.at = at;
        self.mo.update(at, now);
        let mut fx = vec![Effect::Redraw, Effect::Capture];
        let prm = self.f.params;
        for z in Zone::EDGES {
            if !outer_band(self.f.dock, z, &prm).contains(at) {
                self.off.set(z, false);
            }
        }
        let dprev = self.target.map_or(f32::INFINITY, |t| dist(&self.f, t, at));
        match decide(
            self.target,
            resolve_with(&self.f, at, self.off),
            dprev,
            &prm,
        ) {
            Decision::Keep => self.cand = None,
            Decision::Lift => self.lift(&mut fx),
            Decision::Want(t) => match self.mo.dwell(&prm) {
                // Sweeping past: no snap until the pointer slows down, and drop a stale one.
                None => {
                    self.cand = None;
                    if self.target.is_some() && dprev > prm.break_away {
                        self.lift(&mut fx);
                    }
                }
                Some(d) => {
                    let d = if matches!(t, Target::Outer(_)) {
                        d.max(prm.outer_dwell)
                    } else {
                        d
                    };
                    match self.cand {
                        Some((c, since)) if c == t => {
                            if now.saturating_sub(since) >= d {
                                self.target = Some(t);
                                self.cand = None;
                                fx.push(Effect::Preview(Some(t)));
                            }
                        }
                        _ => self.cand = Some((t, now)),
                    }
                }
            },
        }
        (self.into_drag(), fx)
    }

    pub(super) fn release(mut self) -> (Drag, Vec<Effect>) {
        let src = self.f.src;
        let mut fx = Vec::new();
        let tab = self
            .f
            .arrangement
            .tabs()
            .find(|tab| tab.bounds.contains(self.at));
        if let Some(tab) = tab {
            let target = Target::Tab { to: tab.pane };
            self.target = self.f.allowed(target).then_some(target);
        } else if let (None, Some((candidate, _))) = (self.target, self.cand) {
            // Letting go on a zone still waiting out its delay counts as a drop.
            self.target = Some(candidate);
            fx.push(Effect::Preview(Some(candidate)));
        }
        match self.target {
            Some(target) => fx.push(Effect::Drop { src, target }),
            None => fx.push(Effect::Retarget),
        }
        fx.push(Effect::Capture);
        (
            Drag::Settling {
                pane: src,
                dropped: self.target.is_some(),
            },
            fx,
        )
    }

    /// Back to where the pane came from; never drops.
    pub(super) fn cancel(self) -> (Drag, Vec<Effect>) {
        let mut fx = Vec::new();
        if self.target.is_some() {
            fx.push(Effect::Preview(None));
        }
        fx.push(Effect::Retarget);
        (
            Drag::Settling {
                pane: self.f.src,
                dropped: false,
            },
            fx,
        )
    }
}
