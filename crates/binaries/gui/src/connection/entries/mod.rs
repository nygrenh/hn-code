//! One row per registered master: registry entry plus connection state.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_runtime::ClientSnapshot;
use client_runtime::re_exports::{MasterId, MasterState, Timestamp};
use client_state::view::{DeviceView, MasterPhase};

/// What the masters pane shows of one master.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MasterEntry {
    pub(crate) id: MasterId,
    pub(crate) label: String,
    pub(crate) endpoints: Vec<String>,
    /// Connect-on-start as the runtime loaded it.
    pub(crate) auto_connect: bool,
    pub(crate) state: MasterState,
    pub(crate) last_ready: Option<Timestamp>,
    pub(crate) phase: MasterPhase,
    /// This device on the master, once paired.
    pub(crate) device: Option<DeviceView>,
}

impl MasterEntry {
    /// What the user can do about the current phase, if anything.
    pub(crate) const fn hint(&self) -> Option<&'static str> {
        match (self.state, self.phase) {
            (MasterState::Revoked, _) | (_, MasterPhase::Revoked) => Some(
                "This device was revoked. Remove the master, then connect again with a new connection link.",
            ),
            (_, MasterPhase::WrongMaster) => Some(
                "The server identity does not match this master. Check its address or remove the entry.",
            ),
            (_, MasterPhase::PairingRequired) => Some(
                "The master does not know this device. Remove it and connect again with a new connection link.",
            ),
            (
                _,
                MasterPhase::VersionMismatch { .. }
                | MasterPhase::Disconnected
                | MasterPhase::Connecting
                | MasterPhase::Handshaking
                | MasterPhase::Negotiating
                | MasterPhase::Pairing
                | MasterPhase::Ready
                | MasterPhase::Backoff { .. },
            ) => None,
        }
    }

    /// Whether "connect now" can help.
    pub(crate) fn can_connect(&self) -> bool {
        self.state == MasterState::Active
            && matches!(
                self.phase,
                MasterPhase::Disconnected | MasterPhase::Backoff { .. }
            )
    }

    /// Whether connecting again can help: a retry, or a restarted master after a version mismatch.
    pub(crate) fn reconnectable(&self) -> bool {
        self.can_connect()
            || (self.state == MasterState::Active
                && matches!(self.phase, MasterPhase::VersionMismatch { .. }))
    }

    /// What a version mismatch means and what fixes it, for a master that `local` says runs here.
    pub(crate) fn version_advice(&self, local: bool) -> Option<client_present::Wording> {
        matches!(self.phase, MasterPhase::VersionMismatch { .. })
            .then(|| client_present::version_mismatch(self.phase, local, Some(self.id)))
    }

    pub(crate) fn ready(&self) -> bool {
        self.phase == MasterPhase::Ready
    }
}

/// Every master of `snapshot` that is still in the registry, by label.
pub(crate) fn entries(snapshot: &ClientSnapshot) -> Vec<MasterEntry> {
    let mut rows: Vec<MasterEntry> = snapshot
        .masters()
        .filter_map(|id| snapshot.master(id))
        .filter_map(|master| {
            let record = master.record()?;
            let connection = master.connection();
            Some(MasterEntry {
                id: record.master_id(),
                label: record.label.clone(),
                endpoints: record.endpoints.clone(),
                auto_connect: record.auto_connect,
                state: record.state,
                last_ready: record.last_ready_at,
                phase: connection.phase,
                device: connection.device.clone(),
            })
        })
        .collect();
    rows.sort_by(|a, b| a.label.cmp(&b.label).then(a.id.cmp(&b.id)));
    rows
}
