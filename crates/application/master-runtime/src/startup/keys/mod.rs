//! Key-store reconcile (S3-3 §8.4 step 6): retired and unreferenced provider secrets.
use crate::prelude::*;

use std::{collections::HashSet, sync::Arc};

use catalog::{AbortProfileCredentialReplacement, PageLimit};
use key_store::{KeyAlias, SecretKind};
use observe_base::tracing::{info, warn};

use crate::shared::Shared;

/// Aborts pending replacements and drains the durable retired-credential queue.
///
/// # Errors
///
/// Catalog, key-store and filesystem errors; secrets deleted before the error stay
/// deleted, which is safe because none of them is referenced.
pub(crate) async fn remove_orphan_secrets(shared: &Shared) -> Result<usize, Error> {
    let limit = PageLimit::try_from(1024_u16)
        .map_err(|source| master_runtime_err!(Internal, "invalid reconcile limit", source))?;
    loop {
        let pending = shared
            .call(
                shared.store().list_pending_profile_replacements(limit),
                "pending profile replacements not read",
            )
            .await?;
        if pending.is_empty() {
            break;
        }
        for item in pending {
            shared
                .call(
                    shared.store().abort_profile_credential_replacement(
                        AbortProfileCredentialReplacement {
                            profile_id: item.profile_id,
                            at: item.at,
                        },
                    ),
                    "pending profile replacement not aborted",
                )
                .await?;
        }
    }
    let keys = Arc::clone(&shared.ports.keys);
    let mut removed = 0;
    loop {
        let retired = shared
            .call(
                shared.store().list_retired_credentials(limit),
                "retired credentials not read",
            )
            .await?;
        if retired.is_empty() {
            break;
        }
        for item in retired {
            let alias = KeyAlias::parse(item.credential.as_str()).map_err(|source| {
                Error::key_store(source, "retired credential reference is invalid")
            })?;
            let deleted = shared
                .blocking("delete-retired-provider-secret", {
                    let keys = Arc::clone(&keys);
                    move || match keys.delete(&alias) {
                        Ok(()) => Ok(()),
                        Err(error) if error.kind() == key_store::ErrorKind::NotFound => Ok(()),
                        Err(error) => Err(Error::key_store(
                            error,
                            "retired provider secret not deleted",
                        )),
                    }
                })
                .await;
            match deleted {
                Ok(()) => {
                    shared
                        .call(
                            shared
                                .store()
                                .acknowledge_retired_credential(item.credential),
                            "retired credential not acknowledged",
                        )
                        .await?;
                    removed += 1;
                }
                Err(error) => {
                    warn!(profile = %item.profile_id, error = %error, "retired provider secret not removed")
                }
            }
        }
    }
    if removed > 0 {
        info!(removed, "retired provider secrets removed");
    }
    Ok(removed + remove_unreferenced(shared).await?)
}

/// Deletes provider secrets no profile references (S3-3 §8.4 step 6), such as one
/// written before a crash stopped its metadata insert. Runs before any command and
/// after pending replacements were aborted, so no live write looks orphaned.
async fn remove_unreferenced(shared: &Shared) -> Result<usize, Error> {
    let referenced: HashSet<String> = shared
        .call(
            shared.store().list_credential_refs(),
            "credential references not read",
        )
        .await?
        .into_iter()
        .map(|credential| credential.as_str().to_owned())
        .collect();
    let keys = Arc::clone(&shared.ports.keys);
    let removed = shared
        .blocking("delete-orphan-provider-secrets", move || {
            let stored = keys
                .list(SecretKind::ProviderKey)
                .map_err(|error| Error::key_store(error, "provider secrets not listed"))?;
            let mut removed = 0;
            for alias in stored {
                if referenced.contains(alias.as_str()) {
                    continue;
                }
                match keys.delete(&alias) {
                    Ok(()) => removed += 1,
                    Err(error) if error.kind() == key_store::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(Error::key_store(
                            error,
                            "orphan provider secret not deleted",
                        ));
                    }
                }
            }
            Ok(removed)
        })
        .await?;
    if removed > 0 {
        info!(removed, "unreferenced provider secrets removed");
    }
    Ok(removed)
}
