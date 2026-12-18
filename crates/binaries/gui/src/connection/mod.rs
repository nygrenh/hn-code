//! Masters: pairing by connection link, connection state, auto-connect,
//! removal, each master's devices and links, and the connect-a-device wizard.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::collections::BTreeMap;
use std::sync::Arc;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::Timestamp;
use client_state::re_exports::{DeviceId, InviteId};
use client_state::view::{CreatedInvite, DeviceInfoView, IntentId, InviteInfoView, Q};

#[cfg(test)]
pub(crate) use connect::connect_blocked;
#[cfg(test)]
use connect::connect_primary;
pub(crate) use connect::{AddForm, ConnectMode};
pub(crate) use control::{Busy, LocalAction, LocalControl, LocalState, Locality, is_loopback};
pub(crate) use device::{DeviceMsg, DeviceWizard, view as device_view};
pub(crate) use entries::MasterEntry;
pub(crate) use invite::SecretText;
pub(crate) use name::{DeviceName, NameMsg, view as device_rename_view};
pub(crate) use place::{LOCAL_LABEL, master_place, master_subject};
pub(crate) use requests::Request;
pub(crate) use update::Routed;
pub(crate) use view::{add_view, remove_view, revoke_view, view};
pub(crate) use when::Clock;

use status::Status;

mod autostart;
mod connect;
mod control;
mod device;
mod entries;
mod fresh;
pub(crate) mod invite;
mod local;
mod name;
mod place;
mod requests;
mod status;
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
    CredentialSaveFailed(MasterId),
    /// The connect form's primary action.
    ConnectGo,
    ConnectMode(ConnectMode),
    ToggleReveal,
    LocalStarted(Result<SecretText, Arc<Error>>),
    /// Start, stop or restart the local master shown for this entry.
    LocalDo(MasterId, LocalAction),
    /// Re-reads the local master's status.
    LocalRefresh(MasterId),
    /// A local status check (no action) or action finished.
    LocalDone(Option<LocalAction>, Result<LocalState, Arc<Error>>),
    /// The launch-time check that the local master runs finished.
    Autostarted(Result<LocalState, Arc<Error>>),
    OpenLog,
    LogOpened(Result<(), Arc<Error>>),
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
    Added(Result<MasterId, Arc<Error>>),
    Connect(MasterId),
    Disconnect(MasterId),
    AutoConnect(MasterId, bool),
    AutoConnectSaved(MasterId, Result<bool, Arc<Error>>),
    RemoveAsk(MasterId),
    RemoveRevoke(bool),
    RemoveConfirm,
    RemoveCancel,
    Removed(MasterId, Result<(), Arc<Error>>),
    Refresh,
    RenameStart(DeviceId),
    DeviceName(NameMsg),
    RevokeAsk(Q<DeviceId>),
    RevokeConfirm,
    RevokeCancel,
    RevokeInvite(Q<InviteId>),
    DismissStatus,
    /// Moves stale data aside and starts the local master again.
    StartFresh,
    /// The stale data folder was moved aside, or could not be.
    FreshMoved(Result<std::path::PathBuf, Arc<Error>>),
}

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
}

impl Detail {
    pub(crate) const fn new(master: MasterId) -> Self {
        Self {
            master,
            devices: None,
            invites: None,
        }
    }
}

/// The masters pane state.
#[derive(Clone, Debug, Default)]
pub(crate) struct Connections {
    pub(crate) starting_local: bool,
    pub(crate) local_form: Option<crate::app::LayerId>,
    pub(crate) pair_form: Option<crate::app::LayerId>,
    pub(super) connect_feedback_owner: Option<crate::app::LayerId>,
    pub(crate) local_data_dir: Option<std::path::PathBuf>,
    pub(crate) local: LocalControl,
    /// Registered masters from the latest snapshot.
    pub(crate) masters: Vec<MasterEntry>,
    pub(crate) auto_connect: BTreeMap<MasterId, Toggle>,
    pub(crate) detail: Option<Detail>,
    pub(crate) pairing_mode: Option<ConnectMode>,
    /// The master an invite is being redeemed on.
    pub(crate) pairing: Option<MasterId>,
    pub(crate) removing: Option<MasterId>,
    pub(crate) pair_request: Option<(IntentId, MasterId)>,
    pub(crate) revoke_self: Option<(IntentId, MasterId)>,
    status: Option<Status>,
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

    #[cfg(test)]
    pub(crate) fn feedback_wording(
        &self,
    ) -> Option<(crate::app::Severity, client_present::Wording)> {
        self.status
            .as_ref()
            .map(|status| (status.severity(), status.wording()))
    }

    /// Whether the last feedback is a warning or an error.
    pub(crate) fn feedback_failed(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| status.severity() != crate::app::Severity::Info)
    }

    fn feedback(&mut self, status: Status) {
        self.status = Some(status);
    }

    /// The detail of `master`, if it is the selected one.
    fn detail_of(&mut self, master: MasterId) -> Option<&mut Detail> {
        self.detail
            .as_mut()
            .filter(|detail| detail.master == master)
    }
}
