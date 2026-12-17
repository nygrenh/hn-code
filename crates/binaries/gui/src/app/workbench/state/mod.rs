//! The part of an arrangement that a layout undo puts back.
use crate::prelude::*;

use std::sync::Arc;

use crate::dock::{Node, Pane, Panes};

use super::Workbench;

#[derive(Clone, Debug)]
pub(crate) struct LayoutState {
    tree: Arc<Node>,
    shown: Panes<bool>,
    active: Pane,
    maximized: Option<Pane>,
}

impl Workbench {
    pub(crate) fn layout_state(&self) -> LayoutState {
        LayoutState {
            tree: Arc::clone(&self.tree),
            shown: self.shown,
            active: self.active,
            maximized: self.maximized,
        }
    }

    pub(crate) fn matches(&self, state: &LayoutState) -> bool {
        self.tree == state.tree
            && self.shown == state.shown
            && self.active == state.active
            && self.maximized == state.maximized
    }

    /// Puts `before` back if the arrangement is still `after`.
    pub(crate) fn restore(&mut self, before: LayoutState, after: &LayoutState) -> bool {
        let unchanged = self.matches(after);
        if unchanged {
            self.tree = before.tree;
            self.shown = before.shown;
            self.active = before.active;
            self.maximized = before.maximized;
            self.reserve_splits();
            self.touch();
        }
        unchanged
    }
}
