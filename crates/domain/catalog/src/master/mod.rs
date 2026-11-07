//! The `master_metadata` singleton and the identity check (S3-3 §2.1).
use crate::prelude::*;

use id_base::{MasterId, STATIC_PUB_LEN};

use crate::{BootEpoch, TombstoneFloor};

text_newtype!(
    /// The master's display name.
    MasterDisplayName,
    "display_name",
    1,
    64
);

/// Which backend holds the master's keys.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum KeyStoreBackend {
    /// Files under the data directory.
    File,
    /// The operating system's key store.
    Os,
}

/// The fields written once at first start; `master_id` is derived from the key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewMaster {
    /// The Noise static public key.
    pub static_pub: [u8; STATIC_PUB_LEN],
    /// Key-store backend.
    pub key_store_backend: KeyStoreBackend,
    /// Display name.
    pub display_name: MasterDisplayName,
    /// First start time.
    pub created_at: Timestamp,
}

/// The fields of [`MasterMetadata`], validated together on construction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MasterParts {
    /// Fingerprint of `static_pub`.
    pub master_id: MasterId,
    /// The Noise static public key.
    pub static_pub: [u8; STATIC_PUB_LEN],
    /// Key-store backend.
    pub key_store_backend: KeyStoreBackend,
    /// Display name.
    pub display_name: MasterDisplayName,
    /// First start time.
    pub created_at: Timestamp,
    /// Startup counter.
    pub boot_epoch: BootEpoch,
    /// Highest pruned tombstone seq.
    pub tombstone_floor: TombstoneFloor,
    /// Default profile of new sessions.
    pub default_profile: Option<ProfileId>,
    /// Profile used for automatic titles.
    pub title_profile: Option<ProfileId>,
}

/// Validated master metadata.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MasterMetadata {
    parts: MasterParts,
}

impl MasterMetadata {
    /// Validates the stored singleton by recomputing the fingerprint.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Corrupt`] when `master_id` is not the fingerprint of
    /// `static_pub`.
    pub fn from_parts(parts: MasterParts) -> Result<Self, Error> {
        if MasterId::from_static_pub(&parts.static_pub) != parts.master_id {
            return Err(catalog_err!(
                Corrupt {
                    entity: CatalogEntity::Master,
                    detail: "master id does not match the static key fingerprint"
                },
                "master id does not match the static key fingerprint"
            ));
        }
        Ok(Self { parts })
    }

    /// Returns the validated fields.
    #[must_use]
    pub const fn parts(&self) -> &MasterParts {
        &self.parts
    }

    /// Checks the key loaded from the key store at startup.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::IdentityMismatch`] when it is not this master's key; the
    /// master must refuse to start.
    pub fn ensure_identity(&self, loaded: &[u8; STATIC_PUB_LEN]) -> Result<(), Error> {
        if MasterId::from_static_pub(loaded) != self.parts.master_id {
            return Err(catalog_err!(
                IdentityMismatch,
                "key store identity does not match the master database"
            ));
        }
        Ok(())
    }
}
