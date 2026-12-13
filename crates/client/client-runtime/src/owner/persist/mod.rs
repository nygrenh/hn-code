//! Registry and credential writes, queued to the store worker.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::{MasterState, StoreWrite};
use id_base::{DeviceId, MasterId};
use key_store::DeviceCredential;
use time_base::Timestamp;

use super::Owner;
use crate::worker::StoreJob;

impl Owner {
    /// Stores the credential, then the registry entry, of a newly paired master.
    pub(super) fn store_pairing(&mut self, master: MasterId, device: DeviceId) {
        let Some(slot) = self.slots.get_mut(&master) else {
            return;
        };
        slot.record.device_id = device;
        slot.record.state = MasterState::Active;
        let credential = DeviceCredential::new(slot.device.clone(), slot.record.master_key);
        let record = slot.record.clone();
        self.enqueue(StoreJob::SavePairing {
            master,
            credential,
            record,
        });
    }

    /// Deletes a removed master's credential and everything stored for it.
    pub(super) fn forget(&mut self, master: MasterId) {
        self.enqueue(StoreJob::Forget { master });
    }

    /// Mirrors a store write in the registry entries snapshots show, then queues it.
    pub(super) fn persist(&mut self, write: StoreWrite) {
        if let StoreWrite::PutIntent { intent, stored } = write {
            self.put_intent(intent, stored);
            return;
        }
        match &write {
            StoreWrite::MasterReady { master } => {
                if let (Some(slot), Ok(now)) = (self.slots.get_mut(master), Timestamp::now()) {
                    slot.record.last_ready_at = Some(now);
                }
            }
            StoreWrite::MasterRevoked { master } => {
                if let Some(slot) = self.slots.get_mut(master) {
                    slot.record.state = MasterState::Revoked;
                }
            }
            _ => {}
        }
        self.enqueue(StoreJob::Write(write));
    }
}
