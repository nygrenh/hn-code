//! Connect another device: name it, review, create the link, then wait for
//! the device to use it.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::InviteId;
use iced::Task;

use crate::app::{App, Message};
use crate::wizard::{Effect, Flow, Nav, PhaseState};

use super::{ConnMsg, TTL_CHOICES};

pub(crate) use view::view;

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

/// The wizard's draft and progress.
#[derive(Clone, Debug)]
pub(crate) struct DeviceWizard {
    pub(crate) flow: Flow,
    pub(crate) master: Option<MasterId>,
    pub(crate) label: String,
    pub(crate) ttl_minutes: u32,
    /// The link created by the submission.
    pub(crate) invite: Option<InviteId>,
    pub(crate) revealed: bool,
    /// The device that used the link.
    pub(crate) paired: Option<String>,
}

impl DeviceWizard {
    pub(crate) fn new(master: Option<MasterId>) -> Self {
        Self {
            flow: Flow::new(&STEPS),
            master,
            label: String::new(),
            ttl_minutes: TTL_CHOICES.last().copied().unwrap_or(15),
            invite: None,
            revealed: false,
            paired: None,
        }
    }

    /// Why the current step cannot advance.
    pub(crate) fn blocked(&self) -> Option<&'static str> {
        if self.master.is_none() {
            return Some("Connect a master first");
        }
        if self.label.trim().len() > MAX_LABEL {
            return Some("A name is at most 64 bytes");
        }
        None
    }

    /// Whether the link exists and nobody used it yet.
    pub(crate) const fn waiting(&self) -> bool {
        self.invite.is_some() && self.paired.is_none()
    }
}

impl App {
    /// Opens the wizard on the first connected master.
    pub(super) fn device_open(&mut self) {
        let master = self
            .connection
            .masters
            .iter()
            .find(|m| m.ready())
            .map(|m| m.id);
        self.connection.device = Some(DeviceWizard::new(master));
    }

    /// Applies a wizard event.
    pub(crate) fn device_update(&mut self, message: DeviceMsg) -> Task<Message> {
        let Some(wizard) = self.connection.device.as_mut() else {
            return Task::none();
        };
        match message {
            DeviceMsg::Label(text) if wizard.invite.is_none() => {
                wizard.label = text;
                wizard.flow.touch();
            }
            DeviceMsg::Ttl(minutes) if wizard.invite.is_none() => {
                wizard.ttl_minutes = minutes;
                wizard.flow.touch();
            }
            DeviceMsg::Master(master) if wizard.invite.is_none() => wizard.master = Some(master),
            DeviceMsg::Reveal => wizard.revealed = true,
            DeviceMsg::Copy => return self.device_copy(),
            DeviceMsg::Poll => return self.device_poll(),
            DeviceMsg::Nav(nav) => return self.device_nav(nav),
            _ => {}
        }
        Task::none()
    }

    fn device_nav(&mut self, nav: Nav) -> Task<Message> {
        let Some(wizard) = self.connection.device.as_mut() else {
            return Task::none();
        };
        if wizard.invite.is_some() {
            if !matches!(nav, Nav::Next | Nav::Previous) {
                self.device_close();
            }
            return Task::none();
        }
        let blocked = wizard.blocked();
        match wizard.flow.update(nav, blocked) {
            Effect::Cancel => self.device_close(),
            Effect::Submit | Effect::Retry(_) => self.device_submit(),
            Effect::Focus(forward) => return crate::wizard::focus_step(forward),
            Effect::Moved => return crate::wizard::focus_first(),
            Effect::None | Effect::Finish => {}
        }
        Task::none()
    }

    /// Closes the wizard; the link's code is dropped with it.
    pub(crate) fn device_close(&mut self) {
        self.connection.device = None;
        if let Some(detail) = &mut self.connection.detail {
            detail.created = None;
            detail.revealed = false;
        }
    }

    fn device_submit(&mut self) {
        let Some(wizard) = self.connection.device.as_mut() else {
            return;
        };
        let Some(master) = wizard.master else { return };
        wizard
            .flow
            .submission
            .start(&["Create the connection link"]);
        let (label, ttl) = (wizard.label.trim().to_owned(), wizard.ttl_minutes);
        self.select(master);
        if let Some(detail) = self.connection.detail_of(master) {
            detail.invite_label = label;
            detail.ttl_minutes = ttl;
        }
        if !self.create_invite(master) {
            self.device_failed(crate::errors::with_reason(
                "The connection link was not created",
                "hn-code is not connected to the master",
            ));
        }
    }

    /// The master created the link.
    pub(super) fn device_created(&mut self, invite: InviteId) {
        if let Some(wizard) = &mut self.connection.device {
            wizard.invite = Some(invite);
            wizard.revealed = false;
            wizard.flow.submission.set(0, PhaseState::Done);
        }
    }

    /// Creating the link failed.
    pub(super) fn device_failed(&mut self, text: String) {
        if let Some(wizard) = &mut self.connection.device {
            wizard.flow.submission.set(0, PhaseState::Failed(text));
        }
    }

    fn device_copy(&mut self) -> Task<Message> {
        let link = self
            .connection
            .detail
            .as_ref()
            .and_then(|detail| detail.created.as_ref())
            .map(|created| created.link.expose().to_owned());
        match link {
            Some(link) => {
                self.connection.ok("Connection link copied");
                iced::clipboard::write(link)
            }
            None => Task::none(),
        }
    }

    fn device_poll(&mut self) -> Task<Message> {
        if let Some(wizard) = self.connection.device.as_ref().filter(|w| w.waiting())
            && let Some(master) = wizard.master
        {
            self.request_lists(master);
        }
        Task::none()
    }

    /// Looks for the new device after the lists were refreshed.
    pub(super) fn device_check(&mut self) {
        let Some(wizard) = self.connection.device.as_ref().filter(|w| w.waiting()) else {
            return;
        };
        let (Some(invite), Some(master)) = (wizard.invite, wizard.master) else {
            return;
        };
        let Some(detail) = self
            .connection
            .detail
            .as_ref()
            .filter(|d| d.master == master)
        else {
            return;
        };
        let Some(row) = detail
            .invites
            .iter()
            .flatten()
            .find(|row| row.id == invite && row.used_at.is_some())
        else {
            return;
        };
        let name = match row.used_by {
            Some(id) => detail
                .devices
                .iter()
                .flatten()
                .find(|device| device.id == id)
                .map(|device| device.name.clone()),
            None => Some(String::from("The new device")),
        };
        if let (Some(name), Some(wizard)) = (name, self.connection.device.as_mut()) {
            wizard.paired = Some(name);
        }
    }
}

impl From<DeviceMsg> for Message {
    fn from(message: DeviceMsg) -> Self {
        Self::Connection(ConnMsg::Device(message))
    }
}
