//! Connect another device: name it, review, create the link, then wait for
//! the device to use it.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::view::IntentReply;
use iced::Task;

use crate::app::{App, LayerId, Message};
use crate::form::{Draft, Failure, FieldIssue, PhaseFailure, PhaseState, Submission, Validate};
use crate::wizard::{Effect, Flow, Nav};

use super::{ConnMsg, NewInvite, TTL_CHOICES};

pub(crate) use view::view;

mod submit;
mod view;

/// Longest device label, in bytes.
const MAX_LABEL: usize = 64;
const STEPS: [&str; 2] = ["Name the device", "Review"];

/// Events of the wizard.
#[derive(Clone, Debug)]
pub(crate) enum DeviceMsg {
    Nav(Nav),
    Label(String),
    Ttl(u32),
    Master(MasterId),
    Reveal,
    Copy,
    /// Asks the master whether the link was used.
    Poll,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Phase {
    CreateLink,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum InviteField {
    Label,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum InviteIssue {
    TooLong,
}

#[derive(Debug, PartialEq)]
pub(super) struct LinkDraft {
    pub(super) master: Option<MasterId>,
    pub(super) label: String,
    pub(super) ttl_minutes: u32,
}

impl Validate for LinkDraft {
    type Field = InviteField;
    type Issue = InviteIssue;

    fn validate(&self) -> Vec<FieldIssue<Self::Field, Self::Issue>> {
        (self.label.trim().len() > MAX_LABEL)
            .then_some(FieldIssue {
                field: InviteField::Label,
                issue: InviteIssue::TooLong,
            })
            .into_iter()
            .collect()
    }
}

/// The wizard's draft and progress.
#[derive(Debug)]
pub(crate) struct DeviceWizard {
    pub(crate) flow: Flow,
    draft: Draft<LinkDraft, (Option<MasterId>, String, u32)>,
    pub(super) submission: Option<Submission<Phase, PhaseFailure>>,
    pub(crate) invite: Option<NewInvite>,
    pub(crate) revealed: bool,
}

impl DeviceWizard {
    pub(crate) fn new(master: Option<MasterId>) -> Self {
        let ttl_minutes = TTL_CHOICES.last().copied().unwrap_or(15);
        Self {
            flow: Flow::new(&STEPS),
            draft: Draft::new(
                LinkDraft {
                    master,
                    label: String::new(),
                    ttl_minutes,
                },
                (master, String::new(), ttl_minutes),
            ),
            submission: None,
            invite: None,
            revealed: false,
        }
    }

    pub(super) fn values(&self) -> &LinkDraft {
        self.draft.values()
    }

    pub(crate) fn dirty(&self) -> bool {
        self.invite.is_none()
            && self.draft.is_dirty_by(|draft| {
                (
                    draft.master,
                    draft.label.trim().to_owned(),
                    draft.ttl_minutes,
                )
            })
    }

    pub(super) fn state(&self) -> Option<&PhaseState<PhaseFailure>> {
        self.submission
            .as_ref()
            .and_then(Submission::current)
            .map(|(_, state)| state)
    }

    fn busy(&self) -> bool {
        matches!(
            self.state(),
            Some(
                PhaseState::Preparing(_)
                    | PhaseState::Waiting { .. }
                    | PhaseState::Uncertain { .. }
            )
        )
    }

    pub(super) fn needs_resolution(&self) -> bool {
        matches!(self.state(), Some(PhaseState::Failed(Failure::Verify(_))))
    }

    pub(super) fn blocked(&self, app: &App) -> Option<&'static str> {
        if self
            .values()
            .master
            .and_then(|id| app.connection.entry(id))
            .is_none_or(|entry| !entry.ready())
        {
            return Some("Connect a master first");
        }
        None
    }

    pub(crate) const fn waiting(&self) -> bool {
        self.invite.is_some()
    }

    /// The link is visible only after an explicit request.
    pub(crate) fn shown_link(&self) -> Option<&str> {
        self.invite
            .as_ref()
            .filter(|_| self.revealed)
            .map(|invite| invite.link.expose())
    }
}

impl App {
    pub(super) fn device_open(&mut self) {
        let master = self
            .connection
            .selected()
            .filter(|id| {
                self.connection
                    .entry(*id)
                    .is_some_and(|entry| entry.ready())
            })
            .or_else(|| {
                self.connection
                    .masters
                    .iter()
                    .find(|entry| entry.ready())
                    .map(|entry| entry.id)
            });
        self.layers.set_device(Some(DeviceWizard::new(master)));
    }

    /// Applies a wizard event to the active device layer.
    pub(crate) fn device_update(&mut self, message: DeviceMsg) -> Task<Message> {
        let Some(owner) = self
            .layers
            .device_id()
            .filter(|id| self.layers.focus_key() == Some(*id))
        else {
            return Task::none();
        };
        let Some(wizard) = self.layers.device() else {
            return Task::none();
        };
        if let DeviceMsg::Nav(nav) = message {
            return self.device_nav(owner, nav);
        }
        if wizard.invite.is_some() {
            return match message {
                DeviceMsg::Reveal => {
                    if let Some(wizard) = self.layers.device_mut() {
                        wizard.revealed = true;
                    }
                    Task::none()
                }
                DeviceMsg::Copy => self.device_copy(),
                DeviceMsg::Poll => self.device_poll(),
                _ => Task::none(),
            };
        }
        if wizard.busy() || wizard.needs_resolution() {
            return Task::none();
        }
        if let Some(wizard) = self.layers.device_mut() {
            let draft = wizard.draft.values_mut();
            match message {
                DeviceMsg::Label(text) => draft.label = text,
                DeviceMsg::Ttl(minutes) if TTL_CHOICES.contains(&minutes) => {
                    draft.ttl_minutes = minutes
                }
                DeviceMsg::Master(master) => draft.master = Some(master),
                _ => {}
            }
        }
        Task::none()
    }

    fn device_nav(&mut self, owner: LayerId, nav: Nav) -> Task<Message> {
        let Some(wizard) = self.layers.device() else {
            return Task::none();
        };
        if matches!(nav, Nav::Next | Nav::Previous) {
            return crate::wizard::focus_step(nav == Nav::Next);
        }
        if wizard.invite.is_some() {
            self.complete_form(owner, None);
            return Task::none();
        }
        if wizard.busy() {
            return Task::none();
        }
        let closing = matches!(nav, Nav::Esc | Nav::Cancel | Nav::Discard)
            || nav == Nav::Back && wizard.flow.current() == 0;
        if closing {
            if nav == Nav::Discard || !wizard.dirty() {
                self.complete_form(owner, None);
            } else {
                self.ask_discard();
            }
            return Task::none();
        }
        if wizard.needs_resolution() {
            return Task::none();
        }
        let field_invalid = !wizard.values().validate().is_empty();
        let unavailable = wizard.blocked(self).is_some();
        let Some(wizard) = self.layers.device_mut() else {
            return Task::none();
        };
        match wizard.flow.update(nav, field_invalid || unavailable) {
            Effect::Submit => self.device_submit(owner),
            Effect::Focus(forward) => return crate::wizard::focus_step(forward),
            Effect::Moved => return crate::wizard::focus_first(),
            Effect::None if nav == Nav::Primary && field_invalid => {
                return iced::widget::operation::focus(view::LABEL_ID);
            }
            Effect::None | Effect::Cancel => {}
        }
        Task::none()
    }

    fn device_copy(&mut self) -> Task<Message> {
        let link = self
            .layers
            .device()
            .and_then(|wizard| wizard.invite.as_ref())
            .map(|created| created.link.expose().to_owned());
        match link {
            Some(link) => {
                self.connection.feedback(super::Status::LinkCopied);
                iced::clipboard::write(link)
            }
            None => Task::none(),
        }
    }

    fn device_poll(&mut self) -> Task<Message> {
        if let Some(master) = self
            .layers
            .device()
            .and_then(|wizard| wizard.values().master)
        {
            self.request_lists(master);
        }
        Task::none()
    }

    /// Ends the flow after the new device uses the link.
    pub(super) fn device_check(&mut self) {
        let Some(wizard) = self.layers.device() else {
            return;
        };
        let (Some(invite), Some(master), Some(owner)) = (
            wizard.invite.as_ref(),
            wizard.values().master,
            self.layers.device_id(),
        ) else {
            return;
        };
        let used = self
            .model
            .remote(&client_state::view::ReadRequest::ListInvites(master));
        if let Some(IntentReply::Invites(rows)) = used.value.as_deref()
            && rows
                .iter()
                .any(|row| row.id == invite.id && row.used_at.is_some())
        {
            self.complete_form(owner, None);
            self.connection.feedback(super::Status::LinkUsed);
        }
    }
}

impl From<DeviceMsg> for Message {
    fn from(message: DeviceMsg) -> Self {
        Self::Connection(ConnMsg::Device(message))
    }
}
