//! Confirmation owned by the active editor's layer.
use crate::prelude::*;

use iced::{Element, Task};

use crate::ui::Ctx;
use crate::wizard::Nav;

use super::super::{App, Layer, Message};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Confirmation {
    Discard,
    LeaveWizard,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ConfirmMsg {
    KeepEditing,
    Discard,
}

impl App {
    pub(crate) fn confirm_update(&mut self, message: ConfirmMsg) -> Task<Message> {
        if self.layers.confirmation() != Some(&Confirmation::Discard) {
            return Task::none();
        }
        let parent = self.layers.confirmation_parent();
        self.layers.set_confirmation(None);
        if matches!(message, ConfirmMsg::KeepEditing) || self.layers.focus_key() != parent {
            return Task::none();
        }
        match self.layers.top() {
            Some(Layer::Rekey(_)) => {
                self.layers.set_rekey(None);
                Task::none()
            }
            Some(Layer::Profiles(_)) => self.profiles_nav(Nav::Discard),
            Some(Layer::Wizard(_)) => {
                self.wizard_msg(crate::projects::wizard::WizardMsg::Nav(Nav::Discard))
            }
            Some(Layer::Device(_)) => {
                self.device_update(crate::connection::DeviceMsg::Nav(Nav::Discard))
            }
            Some(Layer::Setup(_)) => {
                self.onboarding_update(crate::onboarding::OnbMsg::Nav(Nav::Discard))
            }
            Some(Layer::Projects(_)) => self.catalog_update(crate::projects::CatalogMsg::Dialog(
                crate::projects::DialogMsg::Close,
            )),
            Some(Layer::Masters) => self.connection_update(crate::connection::ConnMsg::Close),
            Some(Layer::ConnectForm(_)) => {
                self.connection_update(crate::connection::ConnMsg::AddCancel)
            }
            Some(Layer::DeviceRename(_)) => {
                self.connection_update(crate::connection::ConnMsg::RenameCancel)
            }
            Some(Layer::ProjectRename(_)) => self.catalog_update(
                crate::projects::CatalogMsg::Dialog(crate::projects::DialogMsg::RenameCancel),
            ),
            Some(Layer::SessionRename(_)) => {
                self.catalog_update(crate::projects::CatalogMsg::RenameCancel)
            }
            Some(Layer::Resend(_)) => self.catalog_update(crate::projects::CatalogMsg::EditCancel),
            Some(Layer::QueueEdit(_)) => self.queue_update(crate::queue::QueueMsg::DiscardEdit),
            Some(Layer::ApprovalEditor(_)) => {
                self.layers.set_approval_editor(None);
                Task::none()
            }
            Some(
                Layer::Palette(_)
                | Layer::Settings(_)
                | Layer::Sidebar
                | Layer::Choices(_)
                | Layer::Confirmation(_)
                | Layer::DeleteSession(_)
                | Layer::SessionMenu(_)
                | Layer::RevokeDevice(_)
                | Layer::RemoveMaster(_),
            )
            | None => Task::none(),
        }
    }

    pub(crate) fn ask_discard(&mut self) {
        self.layers.set_confirmation(Some(Confirmation::Discard));
    }
}

pub(in crate::app) fn view(app: &App, confirmation: Confirmation, l: Ctx) -> Element<'_, Message> {
    use crate::ui::{Action, ActionKind, ActionState, Modal, ModalSize};

    match confirmation {
        Confirmation::Discard => Modal::new(
            l,
            "Discard your changes?",
            ModalSize::Small,
            crate::ui::para(l, "Your unsaved changes will be lost.", 12.5, l.pal.muted),
            [
                Action::new(
                    "Discard",
                    ActionKind::Danger,
                    ActionState::Enabled(Message::Confirm(ConfirmMsg::Discard)),
                ),
                Action::new(
                    "Keep editing",
                    ActionKind::Secondary,
                    ActionState::Enabled(Message::Confirm(ConfirmMsg::KeepEditing)),
                ),
            ],
            None,
        )
        .into(),
        Confirmation::LeaveWizard => Modal::new(
            l,
            "Keep or remove your changes?",
            ModalSize::Small,
            crate::projects::wizard::leave_question(app, l),
            [],
            None,
        )
        .into(),
    }
}
