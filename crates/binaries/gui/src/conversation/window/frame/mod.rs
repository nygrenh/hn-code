//! What one view's widgets share: its turns, their heights and which are built.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use client_state::re_exports::TurnId;

use super::plan::{Span, tops};
use super::{Anchor, List, ScrollState, window};

/// One view of a windowed transcript.
#[derive(Debug)]
pub(crate) struct Frame {
    pub(super) list: Rc<RefCell<List>>,
    pub(super) turns: Vec<TurnId>,
    built: Vec<bool>,
    /// Heights as last laid out; the estimate until then.
    pub(super) laid: RefCell<Vec<f32>>,
    /// The width the turns are laid out in.
    pub(super) width: Cell<u32>,
    pub(super) span: Span,
    /// The focused turn this view was built for.
    focus: Option<TurnId>,
}

impl ScrollState {
    /// Plans a view of `turns`, building those near the viewport, the ends, the focused
    /// turn with its neighbours and `pinned`.
    pub(crate) fn frame(
        &self,
        turns: Vec<TurnId>,
        estimate: impl Fn(usize) -> f32,
        mut span: Span,
        pinned: impl IntoIterator<Item = usize>,
    ) -> Rc<Frame> {
        let list = self.list();
        if list.viewport > 0.0 {
            // The overscan keeps its share of the viewport.
            span.overscan *= list.viewport / span.viewport.max(1.0);
            span.viewport = list.viewport;
        }
        let heights: Vec<f32> = turns
            .iter()
            .enumerate()
            .map(|(index, turn)| {
                list.measured
                    .get(turn)
                    .map_or_else(|| estimate(index), |(height, _)| *height)
            })
            .collect();
        let offset = (!(list.follow && list.pinned)).then(|| {
            let anchored = list.anchor.and_then(|anchor| {
                let index = turns.iter().position(|turn| *turn == anchor.turn)?;
                let top = *tops(&heights, span.base, span.spacing).get(index)?;
                Some(top + anchor.delta.min(*heights.get(index)?))
            });
            anchored.unwrap_or(list.offset)
        });
        // Keyboard traversal must find the turns beside the focused one.
        let focused = list
            .focus
            .and_then(|focus| turns.iter().position(|turn| *turn == focus));
        let around = focused
            .into_iter()
            .flat_map(|index| index.saturating_sub(1)..=index.saturating_add(1));
        // The ends are where traversal enters the transcript.
        let ends = [0, turns.len().saturating_sub(1)];
        let pins = ends.into_iter().chain(around).chain(pinned);
        let built = window(&heights, offset, span, pins);
        Rc::new(Frame {
            list: Rc::clone(&self.0),
            turns,
            built,
            laid: RefCell::new(heights),
            width: Cell::new(0),
            span,
            focus: list.focus,
        })
    }
}

impl Frame {
    pub(crate) fn is_built(&self, index: usize) -> bool {
        self.built.get(index).copied().unwrap_or(false)
    }

    fn tops(&self) -> Vec<f32> {
        tops(&self.laid.borrow(), self.span.base, self.span.spacing)
    }

    /// The anchor for a viewport at `offset`: the first built turn on screen, whose
    /// position does not depend on estimates below the top, else the first turn on screen.
    pub(super) fn capture(&self, offset: f32, viewport: f32) -> Option<Anchor> {
        let tops = self.tops();
        let laid = self.laid.borrow();
        let below = |index: usize| {
            tops.get(index)
                .zip(laid.get(index))
                .is_some_and(|(top, height)| top + height > offset)
        };
        let first = (0..laid.len()).find(|index| below(*index));
        let built = (0..laid.len()).find(|index| {
            self.is_built(*index)
                && below(*index)
                && tops.get(*index).is_some_and(|top| *top < offset + viewport)
        });
        let index = built.or(first).or_else(|| laid.len().checked_sub(1))?;
        Some(Anchor {
            turn: *self.turns.get(index)?,
            delta: offset - tops.get(index)?,
            height: *laid.get(index)?,
            width: self.measured_width(index),
        })
    }

    fn measured_width(&self, index: usize) -> u32 {
        if self.is_built(index) {
            self.width.get()
        } else {
            0
        }
    }

    /// Where `anchor` now puts the viewport, and the anchor as of this layout.
    pub(super) fn resolve(&self, anchor: Anchor) -> Option<(f32, Anchor)> {
        let index = self.turns.iter().position(|turn| *turn == anchor.turn)?;
        let top = *self.tops().get(index)?;
        let height = *self.laid.borrow().get(index)?;
        let width = self.measured_width(index);
        // A parked turn keeps the measurement its anchor was taken at.
        if width == 0 && height.to_bits() == anchor.height.to_bits() {
            return Some((top + anchor.delta, anchor));
        }
        let delta = anchor.delta_at(height, width);
        let now = Anchor {
            delta,
            height,
            width,
            ..anchor
        };
        Some((top + delta, now))
    }

    /// Whether an unbuilt turn is within `reach` of the viewport at `offset`, or the
    /// focused turn changed, so another view is due.
    pub(super) fn stale(&self, offset: f32, viewport: f32, reach: f32) -> bool {
        if self.list.borrow().focus != self.focus {
            return true;
        }
        let tops = self.tops();
        let (from, to) = (offset - reach, offset + viewport + reach);
        self.laid
            .borrow()
            .iter()
            .zip(&tops)
            .enumerate()
            .any(|(index, (height, top))| !self.is_built(index) && top + height > from && *top < to)
    }
}
