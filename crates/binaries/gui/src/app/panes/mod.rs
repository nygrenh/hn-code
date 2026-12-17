//! Routes pane messages to the workbench and carries out what it cannot do itself.
use crate::prelude::*;

use iced::Task;
use iced::widget::operation;

use crate::conversation;
use crate::dock::Pane;
use crate::layouts;

use super::undo::Undo;
use super::{App, Message};

impl App {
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
                let before = self.workbench.layout_state();
                let l = layouts::default_layout();
                self.workbench.set(l.tree, l.shown);
                if !self.workbench.matches(&before) {
                    let after = self.workbench.layout_state();
                    self.set_undo(Undo::layout(before, after, "Layout reset"));
                }
            }
            Message::ApplyLayout(which) => self.workbench.apply_layout(which),
            Message::SaveLayout => self.workbench.save_current(),
            Message::DeleteLayout(index) => {
                let before = self.workbench.saved().to_vec();
                if let Some(name) = self.workbench.delete_saved(index) {
                    let after = self.workbench.saved().to_vec();
                    let label = format!("Layout deleted · {name}");
                    self.set_undo(Undo::layouts(before, after, label));
                }
            }
            Message::FocusPane(pane) => {
                self.workbench.focus(pane);
                if pane == Pane::Conversation {
                    return operation::focus(conversation::INPUT_ID);
                }
            }
            Message::TogglePane(pane) => self.workbench.toggle(pane),
            Message::PaneMaximize(pane) => self.workbench.toggle_maximize(pane),
            Message::Resize(split, ratio) => self.workbench.resize(split, ratio),
            Message::DividerReleased => self.workbench.release_divider(),
            Message::Activate(pane) => self.workbench.activate(pane),
            Message::MovePane(dir) => self.workbench.move_active(dir),
            Message::DropPane(src, target) => self.workbench.drop_pane(src, target),
            _ => {}
        }
        Task::none()
    }
}
