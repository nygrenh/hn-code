//! Masters: pairing by connection link, connection state, auto-connect,
//! removal, each master's devices and links, and the connect-a-device wizard.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::BTreeMap;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::Timestamp;
use client_state::re_exports::{DeviceId, InviteId};
use client_state::view::{CreatedInvite, DeviceInfoView, IntentId, InviteInfoView};

pub(crate) use connect::{ConnectMode, Opts, connect_blocked, connect_form, connect_primary};
pub(crate) use control::{Busy, LocalAction, LocalControl, LocalState, Locality};
pub(crate) use device::{DeviceMsg, DeviceWizard, view as device_view};
pub(crate) use entries::MasterEntry;
pub(crate) use invite::SecretText;
pub(crate) use place::{LOCAL_LABEL, master_place, master_subject};
pub(crate) use requests::Request;
pub(crate) use update::Routed;
pub(crate) use view::view;
pub(crate) use when::Clock;

mod connect;
mod control;
mod device;
mod entries;
pub(crate) mod invite;
mod local;
mod place;
mod requests;
mod store;
mod update;
mod view;
mod when;

#[cfg(test)]
mod tests;

/// Invite lifetimes offered, in minutes; the master allows 1 to 15.
pub(crate) const TTL_CHOICES: [u32; 3] = [5, 10, 15];

/// Masters pane events. `Debug` never shows a pasted invite.
#[derive(Clone, Debug)]
pub(crate) enum ConnMsg {
    Open,
    /// Opens the connect-a-device wizard.
    ConnectDevice,
    Device(DeviceMsg),
    CredentialSaved(MasterId),
    CredentialSaveFailed(MasterId, String),
    /// The connect form's primary action.
    ConnectGo,
    ConnectMode(ConnectMode),
    ToggleReveal,
    LocalStarted(Result<SecretText, String>),
    /// Start, stop or restart the local master shown for this entry.
    LocalDo(MasterId, LocalAction),
    /// Re-reads the local master's status.
    LocalRefresh(MasterId),
    /// A local status check (no action) or action finished.
    LocalDone(Option<LocalAction>, Result<LocalState, String>),
    OpenLog,
    LogOpened(Result<(), String>),
    Close,
    /// Opens the pane on one master.
    Show(MasterId),
    Select(MasterId),
    AddOpen,
    AddCancel,
    InviteText(SecretText),
    LabelText(String),
    DeviceNameText(String),
    /// `add_master` returned.
    Added(Result<MasterId, String>),
    Connect(MasterId),
    Disconnect(MasterId),
    AutoConnect(MasterId, bool),
    AutoConnectSaved(MasterId, Result<bool, String>),
    RemoveAsk(MasterId),
    RemoveRevoke(bool),
    RemoveConfirm,
    RemoveCancel,
    Removed(MasterId, Result<(), String>),
    Refresh,
    RenameStart(DeviceId),
    RenameText(String),
    RenameSubmit,
    RenameCancel,
    RevokeAsk(DeviceId),
    RevokeConfirm,
    RevokeCancel,
    RevokeInvite(InviteId),
    DismissStatus,
}

/// A line the pane shows about the last action.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Status {
    pub(crate) text: String,
    pub(crate) error: bool,
}

/// The connect form. The pasted link is cleared once it is sent.
#[derive(Clone, Debug)]
pub(crate) struct AddForm {
    pub(crate) open: bool,
    pub(crate) mode: ConnectMode,
    /// Whether the link is shown in clear text.
    pub(crate) reveal: bool,
    /// Whether the primary action was pressed on an invalid form.
    pub(crate) attempted: bool,
    pub(crate) uri: SecretText,
    pub(crate) label: String,
    pub(crate) device_name: String,
}

impl Default for AddForm {
    fn default() -> Self {
        Self {
            open: false,
            mode: ConnectMode::Local,
            reveal: false,
            attempted: false,
            uri: SecretText::default(),
            label: String::new(),
            device_name: invite::default_device_name(),
        }
    }
}

/// A removal waiting for confirmation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RemoveAsk {
    pub(crate) master: MasterId,
    /// Revoke this device on the master first.
    pub(crate) revoke: bool,
}

/// An auto-connect value written this run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Toggle {
    pub(crate) on: bool,
    pub(crate) saving: bool,
}

/// An invite this device just created. `Debug` hides the link, which holds the code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NewInvite {
    pub(crate) id: InviteId,
    pub(crate) expires_at: Timestamp,
    pub(crate) link: SecretText,
}

impl From<CreatedInvite> for NewInvite {
    fn from(created: CreatedInvite) -> Self {
        Self {
            id: created.id,
            expires_at: created.expires_at,
            link: SecretText::new(created.link.reveal().to_owned()),
        }
    }
}

/// The selected master's devices and invites.
#[derive(Clone, Debug)]
pub(crate) struct Detail {
    pub(crate) master: MasterId,
    pub(crate) devices: Option<Vec<DeviceInfoView>>,
    pub(crate) invites: Option<Vec<InviteInfoView>>,
    pub(crate) rename: Option<(DeviceId, String)>,
    pub(crate) confirm_revoke: Option<DeviceId>,
    pub(crate) invite_label: String,
    pub(crate) ttl_minutes: u32,
    /// The invite just created; its code lives only here until dismissed.
    pub(crate) created: Option<NewInvite>,
    /// Whether the user asked to see the link.
    pub(crate) revealed: bool,
}

impl Detail {
    pub(crate) const fn new(master: MasterId) -> Self {
        Self {
            master,
            devices: None,
            invites: None,
            rename: None,
            confirm_revoke: None,
            invite_label: String::new(),
            ttl_minutes: 15,
            created: None,
            revealed: false,
        }
    }

    /// The new invite's link, only once the user asked to see it.
    pub(crate) fn shown_link(&self) -> Option<&str> {
        self.created
            .as_ref()
            .filter(|_| self.revealed)
            .map(|created| created.link.expose())
    }
}

/// The masters pane state.
#[derive(Clone, Debug, Default)]
pub(crate) struct Connections {
    pub(crate) open: bool,
    /// The connect-a-device wizard, when open.
    pub(crate) device: Option<DeviceWizard>,
    pub(crate) starting_local: bool,
    pub(crate) close_after_start: Option<iced::window::Id>,
    pub(crate) local_data_dir: Option<std::path::PathBuf>,
    pub(crate) local: LocalControl,
    /// Registered masters from the latest snapshot.
    pub(crate) masters: Vec<MasterEntry>,
    pub(crate) auto_connect: BTreeMap<MasterId, Toggle>,
    pub(crate) detail: Option<Detail>,
    pub(crate) add: AddForm,
    /// The master an invite is being redeemed on.
    pub(crate) pairing: Option<MasterId>,
    pub(crate) remove: Option<RemoveAsk>,
    pub(crate) removing: Option<MasterId>,
    pub(crate) pair_request: Option<(IntentId, MasterId)>,
    pub(crate) revoke_self: Option<(IntentId, MasterId)>,
    pub(crate) invite_request: Option<(IntentId, MasterId)>,
    pub(crate) status: Option<Status>,
}

impl Connections {
    pub(crate) fn entry(&self, master: MasterId) -> Option<&MasterEntry> {
        self.masters.iter().find(|entry| entry.id == master)
    }

    /// The label to show for `master`.
    pub(crate) fn label(&self, master: MasterId) -> String {
        self.entry(master)
            .map_or_else(|| master.to_short_string(), |entry| entry.label.clone())
    }

    /// Connect-on-start as shown: this run's write, else the loaded value.
    pub(crate) fn auto_connect_of(&self, entry: &MasterEntry) -> Toggle {
        self.auto_connect.get(&entry.id).copied().unwrap_or(Toggle {
            on: entry.auto_connect,
            saving: false,
        })
    }

    pub(crate) fn selected(&self) -> Option<MasterId> {
        self.detail.as_ref().map(|detail| detail.master)
    }

    fn ok(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            error: false,
        });
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            error: true,
        });
    }

    /// The detail of `master`, if it is the selected one.
    fn detail_of(&mut self, master: MasterId) -> Option<&mut Detail> {
        self.detail
            .as_mut()
            .filter(|detail| detail.master == master)
    }
}
