//! UI commands: intents and master registration.
use crate::prelude::*;

use client_state::Input;
use client_state::view::{Intent, MasterSpec, PairingTicket};
use crypto::NoiseKeyPair;
use id_base::MasterId;

use super::{Owner, Slot};
use crate::handle::Command;
use crate::registry::MasterEntry;

impl Owner {
    pub(super) fn on_command(&mut self, command: Command) {
        match command {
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
                    _ => {}
                }
                self.apply(Input::Intent(id, intent));
            }
            Command::AddMaster {
                entry,
                device,
                ticket,
                reply,
            } => {
                let _ignored = reply.send(self.add_master(entry, device, ticket));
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
        entry: MasterEntry,
        device: NoiseKeyPair,
        ticket: PairingTicket,
    ) -> Result<MasterId, Error> {
        let id = entry.id();
        if self.slots.contains_key(&id) {
            return Err(client_runtime_err!(
                AlreadyRegistered,
                "master is already registered"
            ));
        }
        if self.slots.len() >= self.config.max_masters {
            return Err(client_runtime_err!(Busy, "too many masters"));
        }
        let spec = MasterSpec {
            id,
            label: entry.label().to_owned(),
            endpoints: entry.endpoints().to_vec(),
            auto_connect: true,
            ticket: Some(ticket),
        };
        self.slots.insert(id, Slot { entry, device });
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
