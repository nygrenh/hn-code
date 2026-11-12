//! Key-store reconcile (S3-3 §8.4 step 6): provider secrets no profile references.
use crate::prelude::*;

use std::{collections::HashSet, fs, io, sync::Arc};

use catalog::KeyStoreBackend;
use key_store::{KeyAlias, SecretKind};
use observe_base::tracing::{info, warn};

use crate::shared::Shared;

/// The file backend's suffix of provider secrets (S3-3 §1.1).
const PROVIDER_FILE_SUFFIX: &str = ".secret";

/// Deletes provider secrets left by a crash between the secret write and the profile
/// insert, and returns how many were removed.
///
/// Only the file backend can be enumerated; with the OS backend this is a logged no-op.
///
/// # Errors
///
/// Catalog, key-store and filesystem errors; secrets deleted before the error stay
/// deleted, which is safe because none of them is referenced.
pub(crate) async fn remove_orphan_secrets(shared: &Shared) -> Result<usize, Error> {
    if shared.config.parts().key_store_backend != KeyStoreBackend::File {
        info!("key store backend cannot be listed; orphan secrets are not reconciled");
        return Ok(0);
    }
    let referenced: HashSet<String> = shared
        .call(
            shared.store().list_credential_refs(),
            "credential references not read",
        )
        .await?
        .into_iter()
        .map(|credential| credential.as_str().to_owned())
        .collect();
    let keys_dir = shared.dir.keys_dir();
    let keys = Arc::clone(&shared.ports.keys);
    shared
        .blocking("remove-orphan-secrets", move || {
            let entries = match fs::read_dir(&keys_dir) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
                Err(error) => return Err(Error::io(error, "key directory unreadable")),
            };
            let mut removed = 0;
            for entry in entries {
                let entry =
                    entry.map_err(|source| Error::io(source, "key directory unreadable"))?;
                let name = entry.file_name();
                let Some(alias) = name
                    .to_str()
                    .and_then(|name| name.strip_suffix(PROVIDER_FILE_SUFFIX))
                    .and_then(|alias| KeyAlias::parse(alias).ok())
                    .filter(|alias| alias.kind() == SecretKind::ProviderKey)
                else {
                    continue;
                };
                if referenced.contains(alias.as_str()) {
                    continue;
                }
                match keys.delete(&alias) {
                    Ok(()) => removed += 1,
                    Err(error) if error.kind() == key_store::ErrorKind::NotFound => {}
                    Err(error) => warn!(error = %error, "orphan provider secret not removed"),
                }
            }
            Ok(removed)
        })
        .await
}
