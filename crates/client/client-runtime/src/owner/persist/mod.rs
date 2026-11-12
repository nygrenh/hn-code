//! Credential and registry writes, on the blocking pool in owned tasks.
use crate::prelude::*;

use std::sync::Arc;

use id_base::MasterId;
use key_store::DeviceCredential;

use super::{Internal, Owner};
use crate::events::LocalStoreOperation;

type Failure = (LocalStoreOperation, String);

impl Owner {
    /// Stores the credential, then the registry entry, of a newly paired master.
    pub(super) fn store_pairing(&mut self, master: MasterId) {
        let Some(slot) = self.slots.get(&master) else {
            return;
        };
        let credential = DeviceCredential::new(slot.device.clone(), *slot.entry.key().as_bytes());
        let entry = slot.entry.clone();
        let credentials = Arc::clone(&self.credentials);
        let registry = Arc::clone(&self.registry);
        self.store(
            "store-pairing",
            master,
            LocalStoreOperation::SaveCredential,
            move || {
                credentials
                    .save(master, &credential)
                    .map_err(|error| (LocalStoreOperation::SaveCredential, error.to_string()))?;
                registry
                    .save(&entry)
                    .map_err(|error| (LocalStoreOperation::SaveEntry, error.to_string()))
            },
        );
    }

    /// Deletes a removed master's credential and registry entry.
    pub(super) fn forget(&mut self, master: MasterId) {
        let credentials = Arc::clone(&self.credentials);
        let registry = Arc::clone(&self.registry);
        self.store(
            "forget-master",
            master,
            LocalStoreOperation::Forget,
            move || {
                let failure = |error: Error| (LocalStoreOperation::Forget, error.to_string());
                credentials.delete(master).map_err(failure)?;
                registry.remove(master).map_err(failure)
            },
        );
    }

    /// Runs `work` in an owned task; `operation` names a failure to run it at all.
    fn store<F>(
        &mut self,
        task: &'static str,
        master: MasterId,
        operation: LocalStoreOperation,
        work: F,
    ) where
        F: FnOnce() -> Result<(), Failure> + Send + 'static,
    {
        let pool = self.pool.clone();
        let inputs = self.input_sender.clone();
        let spawned = self.tasks.spawn(task, move |_token| async move {
            let failure = match pool.run(task, work).await {
                Ok(outcome) => outcome.err(),
                Err(error) => Some((operation, error.to_string())),
            };
            // The owner may be shutting down; the write itself is done.
            let _ignored = inputs.send(Internal::Stored { master, failure }).await;
            Ok::<(), Error>(())
        });
        if let Err(error) = spawned {
            self.emit(crate::events::RuntimeEvent::LocalStoreFailed {
                master,
                operation,
                message: error.to_string(),
            });
        }
    }
}
