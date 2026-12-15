//! Confirmation owned by the active editor's layer.
use crate::prelude::*;

use crate::theme::Type;

use iced::{Element, Task};

use crate::ui::Ctx;
use crate::wizard::Nav;

use super::super::{App, Layer, LayerId, Message};

pub(crate) use destructive::{Destructive, named_session};

mod destructive;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Confirmation {
    Discard,
    LeaveWizard,
    Destructive(Destructive),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ConfirmMsg {
    KeepEditing(LayerId),
    Discard(LayerId),
    Apply(LayerId),
}

impl App {
    pub(crate) fn confirm_update(&mut self, message: ConfirmMsg) -> Task<Message> {
        let (owner, discard) = match message {
            ConfirmMsg::KeepEditing(owner) => (owner, false),
            ConfirmMsg::Discard(owner) => (owner, true),
            ConfirmMsg::Apply(owner) => (owner, false),
        };
        if let Some(Confirmation::Destructive(action)) = self.layers.confirmation().copied() {
            if self.layers.focus_key() == Some(owner)
                && matches!(message, ConfirmMsg::KeepEditing(_) | ConfirmMsg::Apply(_))
            {
                self.layers.set_confirmation(None);
                if matches!(message, ConfirmMsg::Apply(_)) {
                    return self.apply_destructive(action);
                }
            }
            return Task::none();
        }
        if matches!(message, ConfirmMsg::Apply(_)) {
            return Task::none();
        }
        if self.layers.focus_key() != Some(owner)
            || self.layers.confirmation() != Some(&Confirmation::Discard)
        {
            return Task::none();
        }
        let parent = self.layers.parent_of(owner);
        self.layers.set_confirmation(None);
        let Some(parent) =
            parent.filter(|parent| discard && self.layers.focus_key() == Some(*parent))
        else {
            return Task::none();
        };
        match self.layers.top() {
            Some(Layer::Profiles(_) | Layer::ConnectForm(_) | Layer::DeviceRename(_)) => {
                self.complete_form(parent, None);
                Task::none()
            }
            Some(Layer::Wizard(_)) => {
                self.wizard_msg(crate::projects::wizard::WizardMsg::Nav(Nav::Discard))
            }
            Some(Layer::Device(_)) => {
                self.device_update(crate::connection::DeviceMsg::Nav(Nav::Discard))
            }
            Some(Layer::Projects(_)) => self.catalog_update(crate::projects::CatalogMsg::Dialog(
                crate::projects::DialogMsg::Close,
            )),
            Some(Layer::Masters) => self.connection_update(crate::connection::ConnMsg::Close),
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
                Layer::Setup
                | Layer::Palette(_)
                | Layer::Settings(_)
                | Layer::Sidebar
                | Layer::Choices(_)
                | Layer::Confirmation(_)
                | Layer::DeleteSession(_)
                | Layer::SessionMenu(_)
                | Layer::RevokeDevice(_)
                | Layer::RemoveMaster(_)
                | Layer::CloseConsent(_),
            )
            | None => Task::none(),
        }
    }

    pub(crate) fn ask_discard(&mut self) {
        self.layers.set_confirmation(Some(Confirmation::Discard));
    }
}

pub(in crate::app) fn view(
    app: &App,
    owner: LayerId,
    confirmation: Confirmation,
    l: Ctx,
) -> Element<'_, Message> {
    use crate::ui::{Action, ActionKind, ActionState, Modal, ModalSize};

    match confirmation {
        Confirmation::Destructive(action) => destructive::view(app, owner, action, l),
        Confirmation::Discard => Modal::new(
            l,
            "Discard your changes?",
            ModalSize::Small,
            crate::ui::para(
                l,
                "Your unsaved changes will be lost.",
                Type::Small,
                l.pal.muted,
            ),
            [
                Action::new(
                    "Discard",
                    ActionKind::Danger,
                    ActionState::Enabled(Message::Confirm(ConfirmMsg::Discard(owner))),
                ),
                Action::new(
                    "Keep editing",
                    ActionKind::Secondary,
                    ActionState::Enabled(Message::Confirm(ConfirmMsg::KeepEditing(owner))),
                ),
            ],
            None,
        )
        .into(),
        Confirmation::LeaveWizard => Modal::new(
            l,
            "Keep or remove your changes?",
            ModalSize::Small,
            crate::projects::wizard::leave_question(app, owner, l),
            [],
            None,
        )
        .into(),
    }
}
