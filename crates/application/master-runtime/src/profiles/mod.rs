//! The profile service (S3-1 §2.11): metadata in the catalog, secrets in the key store.
//! Secrets are never logged, digested, returned or stored in idempotency outcomes.
use crate::prelude::*;

use std::sync::Arc;

use catalog::{
    Actor, CredentialRef, IdempotencyClaim, IdempotencyOutcome, IdempotentWrite, ModelProfile,
    ModelServer, PageLimit, ProfileListing, RemoveProfile, SecretState, SetModelServer,
};
use id_base::{IdempotencyKey, ProfileId};
use key_store::{KeyAlias, WriteOnlySecret};
use observe_base::tracing::warn;

use crate::{
    AddProfile, CommandOutcome, UpdateProfile,
    digest::{CommandIdentity, reference},
    ids,
    shared::Shared,
    startup::now,
};

mod encode;

/// Adds a profile; its secret is written to the key store before the metadata.
pub(crate) async fn add_profile(
    shared: &Shared,
    command: AddProfile,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<ModelProfile>, Error> {
    let identity = CommandIdentity::new("add_profile")?
        .field(command.name.as_str().as_bytes())
        .field(&encode::provider(&command.provider))
        .field(command.model.as_str().as_bytes())
        .optional(command.base_url.as_ref().map(|url| url.as_str().as_bytes()))
        .field(&encode::params(&command.params))
        .field(&[u8::from(command.secret.is_some())]);
    let reference = reference(by, shared.master_id, key);
    if let Some(profile) = replay(shared, identity.peek(), reference).await? {
        return Ok(profile);
    }
    let profile_id = ids::mint(ProfileId::random)?;
    let secret = match command.secret {
        Some(secret) => {
            let credential = CredentialRef::for_profile_version(profile_id, 1);
            store_secret(shared, &credential, secret).await?;
            SecretState::Set(credential)
        }
        None => SecretState::None,
    };
    let at = now()?;
    let add = catalog::AddProfile {
        profile_id,
        name: command.name,
        provider: command.provider,
        model: command.model,
        base_url: command.base_url,
        params: command.params,
        secret: secret.clone(),
        by,
        at,
    };
    let write = write(identity.claim(reference, at), profile_id)?;
    match shared
        .call(shared.store().add_profile(add, write), "profile not added")
        .await
    {
        Ok(profile) => Ok(CommandOutcome {
            value: profile,
            replayed: false,
        }),
        Err(error) => {
            if let SecretState::Set(credential) = secret {
                delete_secret(shared, &credential).await;
            }
            Err(error)
        }
    }
}

/// Updates profile metadata in one catalog transaction; the store revalidates the
/// result under the kind's rules.
pub(crate) async fn update_profile(
    shared: &Shared,
    command: UpdateProfile,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<ModelProfile>, Error> {
    let base_url = match &command.base_url {
        None => vec![0],
        Some(None) => vec![1],
        Some(Some(url)) => [&[2], url.as_str().as_bytes()].concat(),
    };
    let identity = CommandIdentity::new("update_profile")?
        .field(command.profile_id.as_bytes())
        .field(&command.expected_revision.get().to_be_bytes())
        .optional(command.name.as_ref().map(|name| name.as_str().as_bytes()))
        .optional(
            command
                .model
                .as_ref()
                .map(|model| model.as_str().as_bytes()),
        )
        .field(&base_url)
        .optional(command.params.as_ref().map(encode::params).as_deref())
        .optional(command.provider.as_ref().map(encode::provider).as_deref());
    let reference = reference(by, shared.master_id, key);
    if let Some(profile) = replay(shared, identity.peek(), reference).await? {
        return Ok(profile);
    }
    let at = now()?;
    let profile_id = command.profile_id;
    let update = catalog::UpdateProfile {
        profile_id,
        expected_revision: command.expected_revision,
        name: command.name,
        model: command.model,
        base_url: command.base_url,
        params: command.params,
        provider: command.provider,
        by,
        at,
    };
    let write = write(identity.claim(reference, at), profile_id)?;
    let profile = shared
        .call(
            shared.store().update_profile(update, write),
            "profile not updated",
        )
        .await?;
    Ok(CommandOutcome {
        value: profile,
        replayed: false,
    })
}

/// Replaces a profile's secret.
pub(crate) async fn set_profile_secret(
    shared: &Shared,
    profile_id: ProfileId,
    secret: WriteOnlySecret,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<ModelProfile>, Error> {
    let identity = CommandIdentity::new("set_profile_secret")?.field(profile_id.as_bytes());
    let reference = reference(by, shared.master_id, key);
    let digest = identity.peek().1;
    if let Some(profile) = replay(shared, identity.peek(), reference).await? {
        return Ok(profile);
    }
    let at = now()?;
    let candidate = shared
        .call(
            shared.store().begin_profile_credential_replacement(
                catalog::BeginProfileCredentialReplacement {
                    profile_id,
                    candidate: None,
                    reference,
                    digest,
                    at,
                },
            ),
            "profile secret replacement not started",
        )
        .await?;
    if let Err(error) = store_secret(shared, &candidate, secret).await {
        drop(
            shared
                .call(
                    shared.store().abort_profile_credential_replacement(
                        catalog::AbortProfileCredentialReplacement { profile_id, at },
                    ),
                    "profile secret replacement not aborted",
                )
                .await,
        );
        return Err(error);
    }
    let outcome = IdempotencyOutcome::try_from(profile_id.as_bytes().to_vec())
        .map_err(|source| Error::catalog(source, "invalid outcome"))?;
    let profile = shared
        .call(
            shared.store().publish_profile_credential_replacement(
                catalog::PublishProfileCredentialReplacement {
                    profile_id,
                    candidate,
                    reference,
                    by,
                    at,
                    outcome,
                },
            ),
            "profile secret not recorded",
        )
        .await?;
    Ok(CommandOutcome {
        value: profile,
        replayed: false,
    })
}

/// Removes a profile nothing references, then its secret.
pub(crate) async fn remove_profile(
    shared: &Shared,
    profile_id: ProfileId,
    by: Actor,
    key: IdempotencyKey,
) -> Result<CommandOutcome<()>, Error> {
    let identity = CommandIdentity::new("remove_profile")?.field(profile_id.as_bytes());
    let reference = reference(by, shared.master_id, key);
    if let Some(record) = shared
        .call(
            shared.store().idempotency_lookup(reference),
            "idempotency read failed",
        )
        .await?
    {
        let (kind, digest) = identity.peek();
        record
            .replay(&kind, &digest)
            .map_err(|source| Error::catalog(source, "profile removal replay refused"))?;
        return Ok(CommandOutcome {
            value: (),
            replayed: true,
        });
    }
    let active_credential = shared
        .call(
            shared.store().get_profile(profile_id),
            "profile read failed",
        )
        .await
        .ok()
        .and_then(|profile| match profile.parts().secret.clone() {
            SecretState::Set(credential) => Some(credential),
            SecretState::None => None,
        });
    let at = now()?;
    let command = RemoveProfile { profile_id, by, at };
    let write = write(identity.claim(reference, at), profile_id)?;
    shared
        .call(
            shared.store().remove_profile(command, write),
            "profile not removed",
        )
        .await?;
    // Removal queues the active immutable alias in the catalog transaction. Delete
    // immediately when possible; startup drains failures without enumeration.
    if let Some(credential) = active_credential {
        delete_secret(shared, &credential).await;
    }
    Ok(CommandOutcome {
        value: (),
        replayed: false,
    })
}

/// Lists profiles with their usage; no secret is read.
pub(crate) async fn list_profiles(
    shared: &Shared,
    limit: PageLimit,
) -> Result<Vec<ProfileListing>, Error> {
    shared
        .call(shared.store().list_profiles(limit), "profiles not listed")
        .await
}

/// Lists the servers that profiles use.
pub(crate) async fn list_model_servers(shared: &Shared) -> Result<Vec<ModelServer>, Error> {
    shared
        .call(
            shared.store().list_model_servers(),
            "model servers not listed",
        )
        .await
}

/// Replaces the settings of a server.
pub(crate) async fn set_model_server(
    shared: &Shared,
    command: SetModelServer,
) -> Result<ModelServer, Error> {
    shared
        .call(
            shared.store().set_model_server(command),
            "model server not changed",
        )
        .await
}

async fn replay(
    shared: &Shared,
    identity: (catalog::CommandKind, catalog::CommandDigest),
    reference: catalog::IdempotencyRef,
) -> Result<Option<CommandOutcome<ModelProfile>>, Error> {
    let Some(record) = shared
        .call(
            shared.store().idempotency_lookup(reference),
            "idempotency read failed",
        )
        .await?
    else {
        return Ok(None);
    };
    let outcome = record
        .replay(&identity.0, &identity.1)
        .map_err(|source| Error::catalog(source, "profile replay refused"))?;
    let profile_id = ProfileId::try_from(outcome.as_bytes())
        .map_err(|source| master_runtime_err!(Internal, "stored outcome is invalid", source))?;
    let profile = shared
        .call(
            shared.store().get_profile(profile_id),
            "profile read failed",
        )
        .await?;
    Ok(Some(CommandOutcome {
        value: profile,
        replayed: true,
    }))
}

async fn store_secret(
    shared: &Shared,
    credential: &CredentialRef,
    secret: WriteOnlySecret,
) -> Result<(), Error> {
    let keys = Arc::clone(&shared.ports.keys);
    let alias = KeyAlias::parse(credential.as_str())
        .map_err(|source| Error::key_store(source, "provider credential reference is invalid"))?;
    shared
        .blocking("store-provider-secret", move || {
            keys.put_provider_key_if_absent(&alias, secret)
                .map_err(|source| Error::key_store(source, "provider secret not stored"))
        })
        .await
}

/// Deletes a candidate whose catalog publication failed.
async fn delete_secret(shared: &Shared, credential: &CredentialRef) {
    let keys = Arc::clone(&shared.ports.keys);
    let Ok(alias) = KeyAlias::parse(credential.as_str()) else {
        return;
    };
    let deleted = shared
        .blocking("delete-provider-secret", move || {
            match keys.delete(&alias) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == key_store::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(Error::key_store(error, "provider secret not deleted")),
            }
        })
        .await;
    if let Err(error) = deleted {
        warn!(error = %error, "provider secret left for retry");
    }
}

fn write(claim: IdempotencyClaim, profile_id: ProfileId) -> Result<IdempotentWrite, Error> {
    Ok(IdempotentWrite {
        claim,
        outcome: IdempotencyOutcome::try_from(profile_id.as_bytes().to_vec())
            .map_err(|source| Error::catalog(source, "invalid outcome"))?,
    })
}
