//! UI commands: intents and master registration.
use crate::prelude::*;

use std::sync::Arc;

use client_state::view::{Intent, MasterSpec, PairingTicket};
use client_state::{Input, RegistryRecord};
use crypto::NoiseKeyPair;
use id_base::MasterId;

use super::{Owner, Slot};
use crate::handle::Command;

impl Owner {
    pub(super) fn on_command(&mut self, command: Command) {
        match command {
            Command::SnapshotAfterCommands { reply } => {
                let _ignored = reply.send(Arc::clone(&self.snapshots.borrow()));
            }
            Command::Intent(id, intent) => {
                match &intent {
                    Intent::OpenSession { session, .. } => {
                        self.sessions.insert(*session);
                    }
                    Intent::CloseSession(session) => {
                        self.sessions.remove(session);
                    }
                    Intent::OpenQueue { session, .. } => {
                        self.queues.insert(*session);
                    }
                    Intent::CloseQueue(session) => {
                        self.queues.remove(session);
                    }
                    Intent::Connect(_)
                    | Intent::Disconnect(_)
                    | Intent::Pair { .. }
                    | Intent::Mutate(_)
                    | Intent::MutateKeyed { .. }
                    | Intent::Read(_)
                    | Intent::ProbeLocalModels { .. }
                    | Intent::SetSessionDefaults { .. }
                    | Intent::SetModelServer { .. }
                    | Intent::ChangeEnvironment { .. }
                    | Intent::SubscribeAttention(_)
                    | Intent::UnsubscribeAttention(_)
                    | Intent::DiscardFailedDraft { .. }
                    | Intent::ResolveConflict { .. } => {}
                }
                self.apply(Input::Intent(id, intent));
            }
            Command::AddMaster {
                record,
                device,
                ticket,
                reply,
            } => {
                let _ignored = reply.send(self.add_master(*record, device, ticket));
            }
            Command::RemoveMaster { master, reply } => {
                let _ignored = reply.send(self.remove_master(master));
            }
            // Handled by the loop.
            Command::Shutdown { reply, .. } => {
                let _ignored = reply.send(Err(Error::shutting_down()));
            }
        }
    }

    fn add_master(
        &mut self,
        record: RegistryRecord,
        device: NoiseKeyPair,
        ticket: PairingTicket,
    ) -> Result<MasterId, Error> {
        let id = record.master_id();
        let mut record = record;
        // Re-pairing a known master: keep its cache, drop only the live state.
        if let Some(known) = self.slots.remove(&id) {
            record.added_at = known.record.added_at;
            self.sessions.retain(|session| session.master() != id);
            self.queues.retain(|session| session.master() != id);
            self.apply(Input::RemoveMaster(id));
            self.live.remove(&id);
        }
        if self.slots.len() >= self.config.max_masters {
            return Err(client_runtime_err!(Busy, "too many masters"));
        }
        let spec = MasterSpec {
            id,
            label: record.label.clone(),
            endpoints: record.endpoints.clone(),
            auto_connect: true,
            ticket: Some(ticket),
            state: record.state,
        };
        self.slots.insert(id, Slot { record, device });
        self.apply(Input::AddMaster(spec));
        self.follow_attention(id);
        Ok(id)
    }

    fn remove_master(&mut self, master: MasterId) -> Result<(), Error> {
        if self.slots.remove(&master).is_none() {
            return Err(client_runtime_err!(
                UnknownMaster,
                "master is not registered"
            ));
        }
        self.sessions.retain(|session| session.master() != master);
        self.queues.retain(|session| session.master() != master);
        self.apply(Input::RemoveMaster(master));
        self.live.remove(&master);
        self.forget(master);
        Ok(())
    }
}
