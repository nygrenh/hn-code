//! Pane visibility, focus and layout operations.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use iced::Task;
use iced::widget::operation;

use crate::conversation;
use crate::dock::{Node, Pane, Panes, Target, Zone, apply};
use crate::layouts::{self, Layout, Which};

use super::{App, Message};

impl App {
    /// Whether a pane is on screen, accounting for maximize.
    pub(crate) fn vis(&self, pane: Pane) -> bool {
        match self.maximized {
            Some(k) => k == pane,
            None => self.shown[pane],
        }
    }

    /// Panes on screen.
    pub(crate) fn visible(&self) -> Panes<bool> {
        Panes::from_fn(|k| self.vis(k))
    }

    /// How many panes are on screen.
    pub(crate) fn visible_count(&self) -> usize {
        self.visible().count()
    }

    /// Shows or hides a pane; the last visible pane stays.
    pub(crate) fn toggle_pane(&mut self, pane: Pane) {
        if self.maximized.take().is_some() {
            return;
        }
        if self.shown[pane] && self.visible_count() <= 1 {
            return;
        }
        self.shown[pane] = !self.shown[pane];
    }

    /// Replaces the layout and visibility.
    pub(crate) fn set_layout(&mut self, tree: Node, shown: Panes<bool>) {
        self.layout = tree;
        self.shown = shown;
        self.maximized = None;
        self.next_split = self.next_split.max(self.layout.max_id().next());
        self.layout_version += 1;
        if !self.shown[self.active_pane] {
            self.active_pane = self.shown.set().next().unwrap_or(Pane::Conversation);
        }
    }

    /// Applies a preset or saved layout.
    pub(crate) fn apply_layout(&mut self, which: Which) {
        let l = match which {
            Which::Builtin(i) => layouts::builtin().into_iter().nth(i),
            Which::Saved(i) => self.saved_layouts.get(i).cloned(),
        };
        if let Some(l) = l.filter(Layout::is_valid) {
            self.set_layout(l.tree, l.shown);
        }
    }

    /// Saves the current arrangement under a fresh name.
    pub(crate) fn save_layout(&mut self) {
        let builtin = layouts::builtin();
        let taken = |n: &str| {
            builtin
                .iter()
                .chain(&self.saved_layouts)
                .any(|l| l.name == n)
        };
        let name = layouts::unique_name("Layout", taken);
        self.saved_layouts.push(Layout {
            name,
            tree: self.layout.clone(),
            shown: self.shown,
        });
    }

    pub(super) fn pane_update(&mut self, message: Message) -> Task<Message> {
        if self.layers.inline().is_some()
            && matches!(
                message,
                Message::Resize(..) | Message::DropPane(..) | Message::Activate(_)
            )
        {
            return Task::none();
        }
        match message {
            Message::ResetLayout => {
                let before = self.undo_layout_state();
                let l = layouts::default_layout();
                self.set_layout(l.tree, l.shown);
                let after = self.undo_layout_state();
                if !before.matches(self) {
                    self.set_undo(crate::app::undo::Undo::layout(
                        before,
                        after,
                        "Layout reset",
                    ));
                }
            }
            Message::ApplyLayout(w) => self.apply_layout(w),
            Message::SaveLayout => self.save_layout(),
            Message::DeleteLayout(i) => {
                if let Some(layout) = self.saved_layouts.get(i) {
                    let before = self.saved_layouts.clone();
                    let name = layout.name.clone();
                    self.saved_layouts.remove(i);
                    self.set_undo(crate::app::undo::Undo::layouts(
                        before,
                        self.saved_layouts.clone(),
                        format!("Layout deleted · {name}"),
                    ));
                }
            }
            Message::FocusPane(k) => {
                if self.maximized.is_some_and(|m| m != k) {
                    self.maximized = None;
                }
                self.shown[k] = true;
                self.active_pane = k;
                if k == Pane::Conversation {
                    return operation::focus(conversation::INPUT_ID);
                }
            }
            Message::TogglePane(k) => self.toggle_pane(k),
            Message::PaneMaximize(k) => {
                self.maximized = if self.maximized == Some(k) {
                    None
                } else {
                    Some(k)
                };
            }
            Message::Resize(id, r) => {
                self.layout.set_ratio(id, r);
                self.dividing = true;
            }
            Message::DividerReleased => self.dividing = false,
            Message::Activate(k) => self.active_pane = k,
            Message::MovePane(dir) => {
                if let Some(t) = self.layout.neighbor(self.active_pane, dir, &self.shown) {
                    let swap = Target::Pane {
                        to: t,
                        zone: Zone::Center,
                    };
                    self.layout = apply(&self.layout, self.active_pane, swap, self.next_split);
                    self.layout_version += 1;
                }
            }
            Message::DropPane(src, target) => {
                self.active_pane = src;
                self.layout = apply(&self.layout, src, target, self.next_split);
                self.next_split = self.next_split.next();
                self.layout_version += 1;
            }
            _ => {}
        }
        Task::none()
    }
}
