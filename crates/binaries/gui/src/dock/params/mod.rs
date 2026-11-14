//! Drag and layout tunables.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::Duration;

/// Tunables of snapping, zones and minimum pane sizes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Params {
    /// Dwell before a new snap target takes effect when the pointer is nearly still.
    pub(crate) dwell_min: Duration,
    /// Dwell when the pointer moves just below `fast_speed`.
    pub(crate) dwell_max: Duration,
    /// Pointer speed (px/s) at or below which the short dwell applies.
    pub(crate) slow_speed: f32,
    /// Pointer speed (px/s) at or above which no snap is sought.
    pub(crate) fast_speed: f32,
    /// Dwell for outer dock-edge targets, which are easy to graze on the way elsewhere.
    pub(crate) outer_dwell: Duration,
    /// How far outside the held zone the pointer may stray before the pane lifts off.
    pub(crate) break_away: f32,
    /// Distance from the held zone within which another zone must be entered deeper to take over.
    pub(crate) hold: f32,
    /// Pointer travel on a title bar before it becomes a drag.
    pub(crate) drag_threshold: f32,
    /// Half-side of a pane's square swap zone as a fraction of its smaller side.
    pub(crate) swap_half: f32,
    /// Outer band: this fraction of the dock dimension, clamped to `outer_min..=outer_max`.
    pub(crate) outer_frac: f32,
    pub(crate) outer_min: f32,
    pub(crate) outer_max: f32,
    /// Smallest pane width a move may squeeze a pane to.
    pub(crate) min_w: f32,
    /// Smallest pane height a move may squeeze a pane to.
    pub(crate) min_h: f32,
}

impl Params {
    /// Values tuned on the mockup.
    pub(crate) const DEFAULT: Self = Self {
        dwell_min: Duration::from_millis(60),
        dwell_max: Duration::from_millis(220),
        slow_speed: 150.0,
        fast_speed: 800.0,
        outer_dwell: Duration::from_millis(120),
        break_away: 20.0,
        hold: 6.0,
        drag_threshold: 6.0,
        swap_half: 0.25,
        outer_frac: 0.06,
        outer_min: 24.0,
        outer_max: 80.0,
        min_w: 280.0,
        min_h: 140.0,
    };
}
