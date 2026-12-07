//! The [`CredentialStore`] port over `hn-code-key-store`: one device keypair per
//! master under the alias `master-<master id hex>` (D9.9).
use crate::prelude::*;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use client_state::{CredentialStore, DeviceCredential as CredentialRef};
use id_base::MasterId;
use key_store::{DeviceCredential, KeyAlias, KeyStore};

use crate::registry::MasterKey;

/// Device credentials in a [`KeyStore`]. Every method blocks on key-store I/O.
pub struct KeyStoreCredentials {
    store: Arc<dyn KeyStore>,
    pins: BTreeMap<MasterId, MasterKey>,
}

impl fmt::Debug for KeyStoreCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KeyStoreCredentials")
            .field("store", &self.store)
            .field("pins", &self.pins.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl KeyStoreCredentials {
    /// Credentials kept in `store`.
    pub fn new(store: Arc<dyn KeyStore>) -> Self {
        Self {
            store,
            pins: BTreeMap::new(),
        }
    }

    /// Records the pinned key [`CredentialStore::ensure_device_key`] stores
    /// next to a new keypair.
    pub fn pin(&mut self, key: MasterKey) {
        self.pins.insert(key.master_id(), key);
    }

    /// The alias of `master`'s credential.
    pub fn alias(master: MasterId) -> KeyAlias {
        KeyAlias::master_credential(master.as_bytes())
    }

    /// Loads `master`'s credential, if one is stored.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LocalStore`] for any key-store failure other than absence.
    pub(crate) fn load(&self, master: MasterId) -> Result<Option<DeviceCredential>, Error> {
        match self.store.get_device_credential(&Self::alias(master)) {
            Ok(credential) => Ok(Some(credential)),
            Err(error) if error.kind() == key_store::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::local_store(
                "device credential could not be read",
                error,
            )),
        }
    }

    /// Stores or replaces `master`'s credential.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LocalStore`]; the previous record, if any, stays.
    pub(crate) fn save(
        &self,
        master: MasterId,
        credential: &DeviceCredential,
    ) -> Result<(), Error> {
        self.store
            .put_device_credential(&Self::alias(master), credential)
            .map_err(|error| Error::local_store("device credential could not be stored", error))
    }

    /// Deletes `master`'s credential. Absence is not an error.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LocalStore`]; the record may remain.
    pub(crate) fn delete(&self, master: MasterId) -> Result<(), Error> {
        match self.store.delete(&Self::alias(master)) {
            Err(error) if error.kind() != key_store::ErrorKind::NotFound => Err(
                Error::local_store("device credential could not be deleted", error),
            ),
            _ => Ok(()),
        }
    }
}

impl CredentialStore for KeyStoreCredentials {
    fn ensure_device_key(
        &mut self,
        master: MasterId,
    ) -> Result<CredentialRef, client_state::Error> {
        let credential = match self.load(master) {
            Ok(Some(credential)) => credential,
            Ok(None) => {
                let pin = self.pins.get(&master).ok_or_else(|| {
                    client_state::Error::port(
                        "credential_store",
                        client_runtime_err!(UnknownMaster, "no pinned key for this master"),
                    )
                })?;
                let credential = DeviceCredential::generate(*pin.as_bytes())
                    .map_err(|error| client_state::Error::port("credential_store", error))?;
                self.save(master, &credential)
                    .map_err(|error| client_state::Error::port("credential_store", error))?;
                credential
            }
            Err(error) => return Err(client_state::Error::port("credential_store", error)),
        };
        Ok(CredentialRef {
            alias: Self::alias(master).as_str().to_owned(),
            public_key: *credential.device_keypair().public_key().as_bytes(),
        })
    }

    fn forget(&mut self, master: MasterId) -> Result<(), client_state::Error> {
        self.delete(master)
            .map_err(|error| client_state::Error::port("credential_store", error))
    }
}
