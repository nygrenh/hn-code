//! Confirmation owned by the active editor's layer.
use crate::prelude::*;

use iced::widget::{column, container, row};
use iced::{Element, Fill, Task};

use crate::theme;
use crate::ui::{Look, MEDIUM};
use crate::wizard::{Nav, outline};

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

pub(in crate::app) fn view(app: &App, confirmation: Confirmation, l: Look) -> Element<'_, Message> {
    let p = l.pal;
    let body = match confirmation {
        Confirmation::Discard => column![
            l.label("Discard your changes?", 15.0, p.text).font(MEDIUM),
            row![
                outline(l, "Keep editing", Message::Confirm(ConfirmMsg::KeepEditing)),
                outline(l, "Discard", Message::Confirm(ConfirmMsg::Discard))
            ]
            .spacing(8),
        ]
        .spacing(12)
        .into(),
        Confirmation::LeaveWizard => crate::projects::wizard::leave_question(app, l),
    };
    let panel = container(body)
        .max_width(460)
        .padding(18)
        .style(theme::bordered(p, p.surface, theme::R_MD));
    container(panel)
        .center(Fill)
        .style(theme::flat(theme::alpha(p.bg, 0.6)))
        .into()
}
