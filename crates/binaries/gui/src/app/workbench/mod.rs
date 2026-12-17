//! The dock arrangement and saved layouts; every change goes through a method here.
use crate::prelude::*;

use std::sync::Arc;

use crate::dock::{Dir, Node, Pane, Panes, SplitId, Target, Zone, apply};
use crate::layouts::{self, Layout, Which};

pub(crate) use state::LayoutState;

mod state;
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(crate) struct Workbench {
    /// Shared with the views of the dock.
    tree: Arc<Node>,
    shown: Panes<bool>,
    maximized: Option<Pane>,
    active: Pane,
    next_split: SplitId,
    saved: Vec<Layout>,
    /// A divider drag is in progress.
    dragging: bool,
    /// Moves when a saved value changes or a tree is committed.
    revision: u64,
}

impl Workbench {
    /// Restores an arrangement; a hidden or missing `active` falls back to a shown pane.
    pub(crate) fn new(
        tree: Node,
        shown: Panes<bool>,
        saved: Vec<Layout>,
        active: Option<Pane>,
    ) -> Self {
        let next_split = tree.max_id().next();
        let active = active
            .filter(|pane| shown[*pane])
            .or_else(|| Pane::ALL.into_iter().find(|pane| shown[*pane]))
            .unwrap_or(Pane::Conversation);
        Self {
            tree: Arc::new(tree),
            shown,
            maximized: None,
            active,
            next_split,
            saved,
            dragging: false,
            revision: 0,
        }
    }

    pub(crate) fn tree(&self) -> &Node {
        &self.tree
    }

    pub(crate) fn shared_tree(&self) -> Arc<Node> {
        Arc::clone(&self.tree)
    }

    /// The panes of the arrangement, ignoring maximize.
    pub(crate) const fn shown(&self) -> Panes<bool> {
        self.shown
    }

    pub(crate) const fn active(&self) -> Pane {
        self.active
    }

    pub(crate) const fn maximized(&self) -> Option<Pane> {
        self.maximized
    }

    pub(crate) fn saved(&self) -> &[Layout] {
        &self.saved
    }

    #[cfg(test)]
    pub(crate) const fn next_split(&self) -> SplitId {
        self.next_split
    }

    pub(crate) const fn dragging(&self) -> bool {
        self.dragging
    }

    pub(crate) const fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether a pane is on screen, accounting for maximize.
    pub(crate) fn is_visible(&self, pane: Pane) -> bool {
        match self.maximized {
            Some(only) => only == pane,
            None => self.shown[pane],
        }
    }

    pub(crate) fn visible(&self) -> Panes<bool> {
        Panes::from_fn(|pane| self.is_visible(pane))
    }

    pub(crate) fn visible_count(&self) -> usize {
        self.visible().count()
    }

    /// The pane the active one would swap with.
    pub(crate) fn neighbor(&self, dir: Dir) -> Option<Pane> {
        self.tree.neighbor(self.active, dir, &self.shown)
    }

    /// Shows or hides a pane, or leaves maximize; the last visible pane stays.
    pub(crate) fn toggle(&mut self, pane: Pane) {
        if self.maximized.take().is_some() {
            return;
        }
        if self.shown[pane] && self.visible_count() <= 1 {
            return;
        }
        self.shown[pane] = !self.shown[pane];
        self.touch();
    }

    /// Shows a pane and makes it active.
    pub(crate) fn focus(&mut self, pane: Pane) {
        if self.maximized.is_some_and(|only| only != pane) {
            self.maximized = None;
        }
        if !self.shown[pane] || self.active != pane {
            self.shown[pane] = true;
            self.active = pane;
            self.touch();
        }
    }

    pub(crate) fn activate(&mut self, pane: Pane) {
        if self.active != pane {
            self.active = pane;
            self.touch();
        }
    }

    pub(crate) fn toggle_maximize(&mut self, pane: Pane) {
        self.maximized = (self.maximized != Some(pane)).then_some(pane);
    }

    /// Swaps the active pane with its neighbor.
    pub(crate) fn move_active(&mut self, dir: Dir) {
        if let Some(to) = self.neighbor(dir) {
            let swap = Target::Pane {
                to,
                zone: Zone::Center,
            };
            self.tree = Arc::new(apply(&self.tree, self.active, swap, self.next_split));
            self.touch();
        }
    }

    pub(crate) fn drop_pane(&mut self, src: Pane, target: Target) {
        self.active = src;
        self.tree = Arc::new(apply(&self.tree, src, target, self.next_split));
        self.next_split = self.next_split.next();
        self.touch();
    }

    /// Moves a divider; the drag lasts until `release_divider`.
    pub(crate) fn resize(&mut self, split: SplitId, ratio: f32) {
        Arc::make_mut(&mut self.tree).set_ratio(split, ratio);
        self.dragging = true;
        self.touch();
    }

    pub(crate) fn release_divider(&mut self) {
        self.dragging = false;
    }

    /// Replaces the arrangement.
    pub(crate) fn set(&mut self, tree: Node, shown: Panes<bool>) {
        self.tree = Arc::new(tree);
        self.shown = shown;
        self.maximized = None;
        self.reserve_splits();
        if !self.shown[self.active] {
            self.active = self.shown.set().next().unwrap_or(Pane::Conversation);
        }
        self.touch();
    }

    /// Applies a preset or saved layout.
    pub(crate) fn apply_layout(&mut self, which: Which) {
        let layout = match which {
            Which::Builtin(i) => layouts::builtin().into_iter().nth(i),
            Which::Saved(i) => self.saved.get(i).cloned(),
        };
        if let Some(layout) = layout.filter(Layout::is_valid) {
            self.set(layout.tree, layout.shown);
        }
    }

    /// Saves the current arrangement under a fresh name.
    pub(crate) fn save_current(&mut self) {
        let builtin = layouts::builtin();
        let taken = |name: &str| {
            builtin
                .iter()
                .chain(&self.saved)
                .any(|layout| layout.name == name)
        };
        let name = layouts::unique_name("Layout", taken);
        self.saved.push(Layout {
            name,
            tree: Node::clone(&self.tree),
            shown: self.shown,
        });
        self.touch();
    }

    /// Removes a saved layout, returning its name.
    pub(crate) fn delete_saved(&mut self, index: usize) -> Option<String> {
        if index >= self.saved.len() {
            return None;
        }
        let removed = self.saved.remove(index);
        self.touch();
        Some(removed.name)
    }

    /// Puts `before` back if the saved layouts are still `after`.
    pub(crate) fn restore_saved(&mut self, before: Vec<Layout>, after: &[Layout]) -> bool {
        let unchanged = self.saved == after;
        if unchanged {
            self.saved = before;
            self.touch();
        }
        unchanged
    }

    #[cfg(test)]
    pub(crate) fn rename_saved(&mut self, index: usize, name: &str) {
        if let Some(layout) = self.saved.get_mut(index) {
            layout.name = name.into();
        }
    }

    fn reserve_splits(&mut self) {
        self.next_split = self.next_split.max(self.tree.max_id().next());
    }

    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}
