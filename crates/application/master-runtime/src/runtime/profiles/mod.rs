//! Model profiles and provider model catalogues.
use crate::prelude::*;

use catalog::{
    Actor, BaseUrl, ModelProfile, ModelServer, PageLimit, ProfileListing, ProviderKind,
    SetModelServer,
};
use id_base::{IdempotencyKey, ProfileId};
use key_store::WriteOnlySecret;

use super::MasterRuntime;
use crate::{
    AddProfile, CommandOutcome, LocalModelsReport, LocalModelsStatus, ModelPage, ModelPageCursor,
    ModelQuery, UpdateProfile, profiles,
};

impl MasterRuntime {
    /// Adds a model profile; its secret goes to the key store and is never returned.
    ///
    /// # Errors
    ///
    /// `Catalog` with `Conflict{name}`, `IdempotencyConflict`, or `Invalid` when the
    /// settings break a rule of the provider kind; `KeyStore` when the secret cannot be
    /// stored, `Timeout`. A secret written before a failed insert is deleted, or
    /// removed at the next start.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn add_profile(
        &self,
        command: AddProfile,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<ModelProfile>, Error> {
        profiles::add_profile(&self.shared, command, by, key).await
    }

    /// Updates a profile's metadata under its expected revision; provider settings are
    /// replaced whole and the kind cannot change. The next turn on it rebuilds its
    /// provider.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Profile}`, `Conflict{revision}` for a stale revision,
    /// `Conflict{name}`, `Invalid{provider_kind}` for a kind change, another `Invalid`
    /// for a broken kind rule, or `IdempotencyConflict`; `Timeout`. Nothing is written
    /// on error.
    ///
    /// # Cancellation
    ///
    /// One catalog transaction with its idempotency record; dropping the future before
    /// it commits leaves the profile unchanged.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn update_profile(
        &self,
        command: UpdateProfile,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<ModelProfile>, Error> {
        let profile_id = command.profile_id;
        let outcome = profiles::update_profile(&self.shared, command, by, key).await;
        self.models.invalidate(profile_id);
        self.profiles_changed();
        outcome
    }

    /// Replaces a profile's secret.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Profile}`, `KeyStore`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn set_profile_secret(
        &self,
        profile_id: ProfileId,
        secret: WriteOnlySecret,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<ModelProfile>, Error> {
        let outcome = profiles::set_profile_secret(&self.shared, profile_id, secret, by, key).await;
        self.models.invalidate(profile_id);
        self.profiles_changed();
        outcome
    }

    /// Removes a profile nothing references, then its secret.
    ///
    /// # Errors
    ///
    /// `Catalog` with `PreconditionFailed{ProfileInUse}` while a session default or the
    /// master selection references it, `NotFound{Profile}`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn remove_profile(
        &self,
        profile_id: ProfileId,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<()>, Error> {
        let outcome = profiles::remove_profile(&self.shared, profile_id, by, key).await;
        self.models.invalidate(profile_id);
        outcome
    }

    /// Lists profiles with their usage counts; secrets are not read.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_profiles(&self, limit: PageLimit) -> Result<Vec<ProfileListing>, Error> {
        profiles::list_profiles(&self.shared, limit).await
    }

    /// Lists the model servers that profiles use, by address.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_model_servers(&self) -> Result<Vec<ModelServer>, Error> {
        profiles::list_model_servers(&self.shared).await
    }

    /// Replaces the settings of a model server; the last writer wins. Limit and order hold at
    /// once for its queue, running requests go on, and the first-token limit holds from the
    /// next turn.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{ModelServer}` when no profile ever used the address, `Timeout`.
    ///
    /// # Cancellation
    ///
    /// One transaction. After a drop during its commit the settings may be stored; the queue
    /// then takes them with the next turn.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn set_model_server(&self, command: SetModelServer) -> Result<ModelServer, Error> {
        let server = profiles::set_model_server(&self.shared, command).await?;
        self.resources.models().configure(&server);
        Ok(server)
    }

    /// Lists the live models at a saved profile's supported local endpoint.
    ///
    /// The master reads the profile once and uses its stored settings and
    /// credential. The check makes no changes and does not retry.
    ///
    /// # Errors
    /// Returns catalog, key-store or provider construction errors. Diagnosed
    /// provider failures are reported in the check result.
    ///
    /// # Deadlines and cancellation
    /// The catalog read and provider probe have their configured deadlines.
    /// Key-store work runs off the executor. Dropping this future aborts the
    /// network probe, with no background fetch or write left to finish.
    ///
    /// # Panics
    /// Never panics.
    pub async fn list_local_models(
        &self,
        profile_id: ProfileId,
    ) -> Result<LocalModelsReport, Error> {
        self.models.list_local_models(profile_id).await
    }

    /// Reads the model list for an unsaved local compatible endpoint. The
    /// address and optional key are used for this request only.
    ///
    /// # Errors
    /// Returns an operational provider error if the check cannot run.
    /// Endpoint and authentication failures are represented in the result.
    ///
    /// # Deadlines and cancellation
    /// The interactive catalogue deadline bounds the operation. Dropping the
    /// future cancels the I/O. There is no retry, persisted state, or background
    /// work left to clean up. Concurrent probes have no ordering guarantee.
    ///
    /// # Panics
    /// Does not panic.
    pub async fn probe_local_models(
        &self,
        base_url: &BaseUrl,
        api_key: Option<&str>,
    ) -> Result<LocalModelsStatus, Error> {
        self.models.probe_local_models(base_url, api_key).await
    }

    /// Lists one page of `kind`'s model catalogue, filtered by `query`, in the
    /// provider's order, starting at `after`. The catalogue is fetched when the cache
    /// is empty or expired, or on [`RefreshPolicy::Refresh`](crate::RefreshPolicy),
    /// unless a fetch started within `catalog_min_refresh`; concurrent reads share one
    /// fetch. A failed fetch keeps the previous snapshot, served as stale. Profiles
    /// never depend on the catalogue.
    ///
    /// # Errors
    ///
    /// `ModelCatalogUnavailable` when `kind` has no catalogue source, or no snapshot is
    /// held and the fetch failed, timed out or was throttled; `ShuttingDown`; `Busy`
    /// when no fetch task could start. Reads write nothing.
    ///
    /// # Deadlines and cancellation
    ///
    /// A fetch is bounded by `catalog_fetch_timeout`. Dropping the future does not
    /// cancel a fetch: the cache owns it and shutdown cancels and joins it.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_models(
        &self,
        kind: ProviderKind,
        query: ModelQuery,
        after: Option<ModelPageCursor>,
        limit: PageLimit,
    ) -> Result<ModelPage, Error> {
        self.catalogs.page(kind, &query, after, limit).await
    }
}
