//! Per-widget dock state kept in the iced tree.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::fonts::Paragraphs;

use std::time::Instant;

use iced::{Point, Rectangle, Size, Vector};

use super::super::drag::{Drag, Time};
use super::super::fit::Arrangement;
use super::super::pane::{Pane, Panes};
use super::super::spring::Springs;
use super::super::target::Target;
use super::super::tree::{Node, SplitId};

/// Smoothed pointer velocity in px/s, sampled once per frame.
#[derive(Debug, Default)]
pub(super) struct PointerVel {
    last: Option<(Point, Time)>,
    pub(super) v: Vector,
}

impl PointerVel {
    pub(super) fn sample(&mut self, at: Point, now: Time) {
        if let Some((p, t)) = self.last {
            let dt = now.saturating_sub(t).as_secs_f32();
            if dt <= 0.0 {
                return;
            }
            let inst = Vector::new((at.x - p.x) / dt, (at.y - p.y) / dt);
            self.v = Vector::new(
                self.v.x + (inst.x - self.v.x) * 0.35,
                self.v.y + (inst.y - self.v.y) * 0.35,
            );
        }
        self.last = Some((at, now));
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct TabFocus(pub(super) bool);

impl iced::advanced::widget::operation::Focusable for TabFocus {
    fn is_focused(&self) -> bool {
        self.0
    }
    fn focus(&mut self) {
        self.0 = true;
    }
    fn unfocus(&mut self) {
        self.0 = false;
    }
}

/// Animation, drag and divider state of one dock.
#[derive(Debug)]
pub(crate) struct DockState {
    pub(super) labels: Paragraphs,
    /// The actual geometry laid out with the pane children.
    pub(super) arrangement: Arrangement,
    pub(super) preferred: Panes<u64>,
    pub(super) next_activation: u64,
    pub(super) tab_focus: Panes<TabFocus>,
    pub(super) tab_pressed: Option<Pane>,
    /// Pane a button press landed in, until the release.
    pub(super) held: Option<Pane>,
    pub(super) springs: Springs,
    /// Targets the last layout pass was built for.
    pub(super) targets: Panes<Rectangle>,
    pub(super) last_tick: Option<Time>,
    pub(super) size: Size,
    pub(super) initialised: bool,
    /// Whether any pane is still moving.
    pub(super) moving: bool,
    pub(super) version: u64,
    pub(super) resizing: Option<SplitId>,
    pub(super) hovered: Option<SplitId>,
    pub(super) drag: Drag,
    pub(super) pv: PointerVel,
    pub(super) active: Option<Pane>,
    pub(super) requested_active: Option<Pane>,
    /// Layout shown once a pane has been dropped, until the app commits it.
    pub(super) preview: Option<Node>,
    /// The layout a snapped drag would produce; outlined, never laid out.
    pub(super) ghost: Option<Target>,
    /// Smoothed top-left of the lifted pane and its velocity.
    pub(super) follow: Option<([f32; 2], [f32; 2])>,
    /// 0 at rest, 1 fully lifted (shrunk).
    pub(super) lift: f32,
    /// `lift` as last committed to the drawn scale, and when.
    pub(super) lift_shown: f32,
    pub(super) lift_at: Time,
    /// Scale of a fully lifted pane, and the grab point on it.
    pub(super) lift_scale: f32,
    pub(super) grab: Vector,
    /// Time zero for the drag clock, and the last frame's time on it.
    pub(super) epoch: Option<Instant>,
    pub(super) now: Time,
}

impl DockState {
    pub(super) fn activate(&mut self, pane: Pane) {
        self.active = Some(pane);
        self.next_activation = self.next_activation.saturating_add(1);
        self.preferred[pane] = self.next_activation;
    }

    pub(super) fn new(version: u64, active: Option<Pane>) -> Self {
        Self {
            labels: Paragraphs::default(),
            arrangement: Arrangement::default(),
            preferred: Panes::default(),
            next_activation: 0,
            tab_focus: Panes::default(),
            tab_pressed: None,
            held: None,
            springs: Springs::default(),
            targets: Panes::default(),
            last_tick: None,
            size: Size::ZERO,
            initialised: false,
            moving: false,
            version,
            resizing: None,
            hovered: None,
            drag: Drag::Idle,
            pv: PointerVel::default(),
            active,
            requested_active: active,
            preview: None,
            ghost: None,
            follow: None,
            lift: 0.0,
            lift_shown: 0.0,
            lift_at: Time::ZERO,
            lift_scale: 1.0,
            grab: Vector::ZERO,
            epoch: None,
            now: Time::ZERO,
        }
    }
}
