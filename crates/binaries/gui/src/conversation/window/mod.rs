//! The windowed transcript: only turns near the viewport are built.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::cell::{Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::rc::Rc;

use client_state::re_exports::TurnId;

use crate::session_ui::follow_after;

pub(crate) use frame::Frame;
pub(crate) use keeper::keeper;
pub(crate) use plan::{Span, window};
#[cfg(test)]
pub(crate) use slot::TurnMark;
pub(crate) use slot::slot;

mod frame;
mod keeper;
mod plan;
mod slot;

/// What stays at the top of the viewport while the history above it changes height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Anchor {
    pub(crate) turn: TurnId,
    /// From the turn's top to the top of the viewport.
    pub(crate) delta: f32,
    /// The turn's height when `delta` was taken.
    height: f32,
    /// The width it was measured at; 0 for an estimate.
    width: u32,
}

impl Anchor {
    /// The delta into a turn now `height` tall at `width`.
    fn delta_at(self, height: f32, width: u32) -> f32 {
        let inside = self.delta >= 0.0 && self.delta <= self.height;
        if !inside {
            // Past the turn's end: keep the distance from that end.
            if self.delta > self.height {
                return height + self.delta - self.height;
            }
            return self.delta;
        }
        if self.width == width || self.height <= 0.0 {
            self.delta.min(height)
        } else {
            // A rewrapped or first measured turn keeps the same fraction above the viewport.
            self.delta * height / self.height
        }
    }
}

/// Where a transcript is scrolled to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct List {
    follow: bool,
    /// Whether layout keeps the end in view; unlike `follow`, false a few pixels above it.
    pinned: bool,
    anchor: Option<Anchor>,
    /// The offset last seen or set, to tell a person's scroll from a layout's.
    offset: f32,
    /// Height of the viewport at the last layout; 0 before the first.
    viewport: f32,
    /// The turn holding keyboard focus.
    focus: Option<TurnId>,
    /// Laid out heights and the width each was measured at.
    measured: HashMap<TurnId, (f32, u32)>,
}

impl Default for List {
    fn default() -> Self {
        Self {
            follow: true,
            pinned: true,
            anchor: None,
            offset: 0.0,
            viewport: 0.0,
            focus: None,
            measured: HashMap::new(),
        }
    }
}

impl List {
    /// Applies a move from `from` to `to` that was not made by layout.
    fn scrolled(&mut self, from: f32, to: f32, max: f32) {
        self.follow = follow_after(self.follow, from, to, max);
        self.pinned = max - to <= 0.5;
        self.offset = to;
    }
}

/// One session's scroll position, shared with the widgets that lay it out.
#[derive(Debug, Default)]
pub(crate) struct ScrollState(Rc<RefCell<List>>);

impl Clone for ScrollState {
    fn clone(&self) -> Self {
        Self(Rc::new(RefCell::new(self.list().clone())))
    }
}

impl PartialEq for ScrollState {
    fn eq(&self, other: &Self) -> bool {
        *self.list() == *other.list()
    }
}

impl ScrollState {
    fn list(&self) -> Ref<'_, List> {
        self.0.borrow()
    }

    fn list_mut(&self) -> RefMut<'_, List> {
        self.0.borrow_mut()
    }

    /// Whether new content keeps the end in view.
    pub(crate) fn follow(&self) -> bool {
        self.list().follow
    }

    /// Stops following, so what is on screen stays where it is.
    #[cfg(test)]
    pub(crate) fn unfollow(&mut self) {
        let mut list = self.list_mut();
        list.follow = false;
        list.pinned = false;
    }

    /// Goes to the end and follows it.
    pub(crate) fn jump_to_end(&mut self) {
        let mut list = self.list_mut();
        list.follow = true;
        list.pinned = true;
    }

    /// Returns to the end if following, as new content arrives.
    pub(crate) fn stick(&mut self) {
        let mut list = self.list_mut();
        list.pinned |= list.follow;
    }

    /// Applies a person's scroll from `from` to `to`, `max` being the end.
    #[cfg(test)]
    pub(crate) fn scrolled(&mut self, from: f32, to: f32, max: f32) {
        self.list_mut().scrolled(from, to, max);
    }

    /// Leaves the end for `offset` px from the top.
    #[cfg(test)]
    pub(crate) fn place(&mut self, offset: f32) {
        self.unfollow();
        let mut list = self.list_mut();
        list.anchor = None;
        list.offset = offset;
    }

    #[cfg(test)]
    pub(crate) fn focused_turn(&self) -> Option<TurnId> {
        self.list().focus
    }

    #[cfg(test)]
    pub(crate) fn offset(&self) -> f32 {
        self.list().offset
    }
}

#[cfg(test)]
mod tests;
