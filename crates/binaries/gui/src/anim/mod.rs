//! Easing, tweens and self-animating widgets. Each widget keeps its tween in widget state and
//! drives its own redraws, so the app needs no timers for hover, expand or pulse effects.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use iced::{Color, Event, window};

pub(crate) use fade::veil;
pub(crate) use pulse::dot;
pub(crate) use reveal::reveal;

mod fade;
mod pulse;
mod reveal;

/// An easing curve on `0..=1`.
pub(crate) type Ease = fn(f32) -> f32;

/// Cubic ease-out.
pub(crate) fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// Cubic bezier easing like CSS `cubic-bezier(x1, y1, x2, y2)`.
pub(crate) fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let (cx, cy) = (3.0 * x1, 3.0 * y1);
    let (bx, by) = (3.0 * (x2 - x1) - cx, 3.0 * (y2 - y1) - cy);
    let (ax, ay) = (1.0 - cx - bx, 1.0 - cy - by);
    let x = |s: f32| ((ax * s + bx) * s + cx) * s;
    let dx = |s: f32| (3.0 * ax * s + 2.0 * bx) * s + cx;
    let t = t.clamp(0.0, 1.0);
    let mut s = t;
    for _ in 0..8 {
        let err = x(s) - t;
        let d = dx(s);
        if err.abs() < 1e-5 || d.abs() < 1e-6 {
            break;
        }
        s = (s - err / d).clamp(0.0, 1.0);
    }
    ((ay * s + by) * s + cy) * s
}

/// Material "standard" easing: quick start, long soft landing.
pub(crate) fn standard(t: f32) -> f32 {
    cubic_bezier(0.2, 0.0, 0.0, 1.0, t)
}

/// Cubic ease-in-out.
pub(crate) fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t.powi(3)
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Linear interpolation.
pub(crate) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Colour interpolation, channel by channel.
pub(crate) fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgba(
        lerp(a.r, b.r, t),
        lerp(a.g, b.g, t),
        lerp(a.b, b.b, t),
        lerp(a.a, b.a, t),
    )
}

/// A value easing towards a target; retargeting continues from the current value.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tween {
    from: f32,
    to: f32,
    start: Option<Instant>,
    dur: Duration,
}

impl Tween {
    /// At rest at `v`.
    pub(crate) const fn at(v: f32) -> Self {
        Self {
            from: v,
            to: v,
            start: None,
            dur: Duration::from_millis(200),
        }
    }

    /// Starts at `from` now and runs towards `to` over `dur`.
    pub(crate) fn run(from: f32, to: f32, dur: Duration) -> Self {
        Self {
            from,
            to,
            start: Some(Instant::now()),
            dur,
        }
    }

    /// `run`, started at `now`.
    pub(crate) const fn run_at(from: f32, to: f32, dur: Duration, now: Instant) -> Self {
        Self {
            from,
            to,
            start: Some(now),
            dur,
        }
    }

    /// Share of the run done, `0..=1`.
    pub(crate) fn progress(&self) -> f32 {
        self.progress_at(Instant::now())
    }

    fn progress_at(&self, now: Instant) -> f32 {
        let total = self.dur.as_secs_f32();
        self.start.map_or(1.0, |s| {
            if total <= 0.0 {
                1.0
            } else {
                (now.saturating_duration_since(s).as_secs_f32() / total).min(1.0)
            }
        })
    }

    /// The eased current value.
    pub(crate) fn value(&self, ease: Ease) -> f32 {
        self.value_at(Instant::now(), ease)
    }

    pub(crate) fn value_at(&self, now: Instant, ease: Ease) -> f32 {
        match self.start {
            None => self.to,
            Some(_) => lerp(self.from, self.to, ease(self.progress_at(now))),
        }
    }

    /// Whether it is still running.
    pub(crate) fn active(&self) -> bool {
        self.start.is_some() && self.progress() < 1.0
    }

    /// Continues from the current value to a new target over `dur`.
    pub(crate) fn retarget(&mut self, to: f32, dur: Duration, ease: Ease) {
        if (to - self.to).abs() > f32::EPSILON {
            self.from = self.value(ease);
            self.to = to;
            self.start = Some(Instant::now());
            self.dur = dur;
        }
    }
}

fn redraw_requested(event: &Event) -> bool {
    matches!(event, Event::Window(window::Event::RedrawRequested(_)))
}
