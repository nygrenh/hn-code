//! A tiling workspace: panes live in a split tree, animate between layouts and can be
//! rearranged by dragging their title bars.
//!
//! Functional core (`tree`, `geom`, `target`, `drag`, `spring`) with no widget types;
//! `widget` is the iced shell.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

pub(crate) use pane::{PANE_COUNT, Pane, Panes};
pub(crate) use target::{Target, apply};
pub(crate) use tree::{Axis, Dir, Node, SplitId, Zone};
#[cfg(test)]
pub(crate) use widget::DockMeasure;
pub(crate) use widget::{Dock, DockView, Handlers};

pub(crate) mod drag;
pub(crate) mod fit;
pub(crate) mod geom;
pub(crate) mod params;
pub(crate) mod spring;
pub(crate) mod target;
pub(crate) mod tree;

mod pane;
mod widget;
