//! Startup (S3-1 §2.1 steps 2-4, S3-3 §8.4): identity check, boot epoch, reconcile.
use crate::prelude::*;

use std::sync::Arc;

use catalog::{BootEpoch, MasterMetadata, MasterStore, NewMaster};
use crypto::NoiseKeyPair;
use id_base::{MasterId, SessionId};
use key_store::KeyAlias;
use time_base::Timestamp;

use crate::{MasterPorts, RuntimeConfig, error::catalog_call};

pub(crate) use keys::remove_orphan_secrets;
pub(crate) use reconcile::reconcile;

mod keys;
mod reconcile;

/// The master's identity after the check.
#[derive(Clone)]
pub(crate) struct Identity {
    pub(crate) keypair: NoiseKeyPair,
    pub(crate) master_id: MasterId,
    pub(crate) epoch: BootEpoch,
}

/// What reconcile leaves for the supervisor.
#[derive(Debug, Default)]
pub(crate) struct Reconciled {
    /// Sessions to activate: open at the crash or not idle.
    pub(crate) activate: Vec<SessionId>,
}

/// Loads the identity, checks it against `master.db` (writing the singleton at first
/// start) and takes the next boot epoch.
///
/// # Errors
///
/// `IdentityMismatch` when the key store holds no identity or another one than the
/// master database records; the master must not start. Key-store and store errors.
pub(crate) async fn identity(
    ports: &MasterPorts,
    config: &RuntimeConfig,
) -> Result<Identity, Error> {
    let deadline = config.parts().store_op_deadline;
    let store: &dyn MasterStore = ports.master_store.as_ref();
    let existing = catalog_call(deadline, store.load_master(), "master read failed").await?;
    let create = existing.is_none();
    let keys = Arc::clone(&ports.keys);
    let keypair = ports
        .pool
        .run("load-master-identity", move || {
            let alias = KeyAlias::master_identity();
            if create {
                keys.get_or_create_identity(&alias)
            } else {
                keys.get_identity(&alias)
            }
        })
        .await
        .map_err(|source| Error::runtime(source, "identity load did not run"))?
        .map_err(|source| match source.kind() {
            key_store::ErrorKind::NotFound => master_runtime_err!(
                IdentityMismatch,
                "the key store holds no identity for this master",
                source
            ),
            _ => Error::key_store(source, "identity not loaded"),
        })?;
    let static_pub = *keypair.public_key().as_bytes();
    let metadata: MasterMetadata = match existing {
        Some(metadata) => {
            metadata
                .ensure_identity(&static_pub)
                .map_err(|source| Error::catalog(source, "identity check failed"))?;
            metadata
        }
        None => {
            let new = NewMaster {
                static_pub,
                key_store_backend: config.parts().key_store_backend,
                display_name: config.parts().display_name.clone(),
                created_at: now()?,
            };
            catalog_call(
                deadline,
                store.initialize_master(new),
                "master not initialized",
            )
            .await?
        }
    };
    let epoch = catalog_call(deadline, store.begin_boot(), "boot epoch not taken").await?;
    Ok(Identity {
        keypair,
        master_id: metadata.parts().master_id,
        epoch,
    })
}

pub(crate) fn now() -> Result<Timestamp, Error> {
    Timestamp::now().map_err(|source| master_runtime_err!(Internal, "clock unavailable", source))
}
