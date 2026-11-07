//! Model-profile metadata. Secrets stay in the key store; only the alias is stored.
use crate::prelude::*;

use catalog::{
    AddProfile, BaseUrl, ContextWindowTokens, CredentialRef, IdempotentWrite, MaxOutputTokens,
    ModelName, ModelProfile, ModelProfileParts, PageLimit, ProfileListing, ProfileName,
    ProfileParams, ProfileUsage, ProviderKind, RemoveProfile, Revision, SecretState,
    SetProfileCredential, TemperatureMilli, Tombstone, TombstoneTarget, UpdateProfile,
};
use id_base::ProfileId;

use crate::{
    columns::{
        ActorColumns, actor_from, bytes_from, effort_from, effort_text, int_from, time_from,
    },
    error::{corrupt, invalid, not_found},
    feed::insert_tombstone,
    idempotency::record_write,
    master::{load as load_master, take_seq},
    page::list_count,
};

const ENTITY: CatalogEntity = CatalogEntity::Profile;

/// Generates a profile select with `$tail` after the `FROM`.
macro_rules! select_profiles {
    ($tail:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query_as!(
            ProfileRow,
            r#"SELECT profile_id AS "profile_id!", name, provider_kind, model, base_url,
                max_output_tokens, context_window_tokens, temperature_milli, reasoning_effort,
                credential_ref, secret_state, created_by_kind, created_by_device, created_at,
                updated_by_kind, updated_by_device, updated_at, revision, change_seq,
                (SELECT COUNT(*) FROM sessions
                   WHERE sessions.default_profile_id = model_profiles.profile_id)
                   AS "used_by_sessions!: i64"
               FROM model_profiles "# + $tail
            $(, $arg)*
        )
    };
}

struct ParamColumns {
    context_window_tokens: Option<i64>,
    max_output_tokens: Option<i64>,
    reasoning_effort: Option<&'static str>,
    temperature_milli: Option<i64>,
}

struct ProfileRow {
    base_url: Option<String>,
    change_seq: i64,
    context_window_tokens: Option<i64>,
    created_at: i64,
    created_by_device: Option<Vec<u8>>,
    created_by_kind: String,
    credential_ref: Option<String>,
    max_output_tokens: Option<i64>,
    model: String,
    name: String,
    profile_id: Vec<u8>,
    provider_kind: String,
    reasoning_effort: Option<String>,
    revision: i64,
    secret_state: String,
    temperature_milli: Option<i64>,
    updated_at: i64,
    updated_by_device: Option<Vec<u8>>,
    updated_by_kind: String,
    used_by_sessions: i64,
}

impl From<ProfileParams> for ParamColumns {
    fn from(params: ProfileParams) -> Self {
        Self {
            context_window_tokens: params
                .context_window_tokens
                .map(|value| i64::from(value.get())),
            max_output_tokens: params.max_output_tokens.map(|value| i64::from(value.get())),
            reasoning_effort: params.reasoning_effort.map(effort_text),
            temperature_milli: params.temperature_milli.map(|value| i64::from(value.get())),
        }
    }
}

impl TryFrom<ProfileRow> for ProfileListing {
    type Error = catalog::Error;

    fn try_from(row: ProfileRow) -> StoreResult<Self> {
        let used_by_sessions = int_from(row.used_by_sessions, ENTITY, "used_by_sessions")?;
        Ok(Self {
            profile: row.try_into()?,
            used_by_sessions,
        })
    }
}

impl TryFrom<ProfileRow> for ModelProfile {
    type Error = catalog::Error;

    fn try_from(row: ProfileRow) -> StoreResult<Self> {
        let secret = match (row.secret_state.as_str(), row.credential_ref) {
            ("none", None) => SecretState::None,
            ("set", Some(credential)) => SecretState::Set(
                CredentialRef::try_from(credential).stored(ENTITY, "credential_ref")?,
            ),
            _ => return Err(corrupt(ENTITY, "secret_state")),
        };
        let params = ProfileParams {
            max_output_tokens: row
                .max_output_tokens
                .map(|value| {
                    let value: u32 = int_from(value, ENTITY, "max_output_tokens")?;
                    MaxOutputTokens::try_from(value).stored(ENTITY, "max_output_tokens")
                })
                .transpose()?,
            context_window_tokens: row
                .context_window_tokens
                .map(|value| {
                    let value: u32 = int_from(value, ENTITY, "context_window_tokens")?;
                    ContextWindowTokens::try_from(value).stored(ENTITY, "context_window_tokens")
                })
                .transpose()?,
            temperature_milli: row
                .temperature_milli
                .map(|value| {
                    let value: u16 = int_from(value, ENTITY, "temperature_milli")?;
                    TemperatureMilli::try_from(value).stored(ENTITY, "temperature_milli")
                })
                .transpose()?,
            reasoning_effort: row
                .reasoning_effort
                .as_deref()
                .map(effort_from)
                .transpose()?,
        };
        Self::from_parts(ModelProfileParts {
            profile_id: ProfileId::from_bytes(bytes_from(row.profile_id, ENTITY, "profile_id")?),
            name: ProfileName::try_from(row.name).stored(ENTITY, "name")?,
            provider_kind: ProviderKind::try_from(row.provider_kind)
                .stored(ENTITY, "provider_kind")?,
            model: ModelName::try_from(row.model).stored(ENTITY, "model")?,
            base_url: row
                .base_url
                .map(|url| BaseUrl::try_from(url).stored(ENTITY, "base_url"))
                .transpose()?,
            params,
            secret,
            created_by: actor_from(
                &row.created_by_kind,
                row.created_by_device,
                ENTITY,
                "created_by",
            )?,
            created_at: time_from(row.created_at, ENTITY, "created_at")?,
            updated_by: actor_from(
                &row.updated_by_kind,
                row.updated_by_device,
                ENTITY,
                "updated_by",
            )?,
            updated_at: time_from(row.updated_at, ENTITY, "updated_at")?,
            revision: Revision::try_from(row.revision).stored(ENTITY, "revision")?,
            change_seq: ChangeSeq::try_from(row.change_seq).stored(ENTITY, "change_seq")?,
        })
    }
}

impl SqliteMasterStore {
    pub(crate) async fn add_profile(
        &self,
        command: AddProfile,
        write: IdempotentWrite,
    ) -> StoreResult<ModelProfile> {
        if let SecretState::Set(credential) = &command.secret {
            ensure_own_credential(credential, command.profile_id)?;
        }
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let seq = take_seq(&mut tx).await?.get();
        let by = ActorColumns::from(command.by);
        let at = command.at.unix_millis();
        let params = ParamColumns::from(command.params);
        let (credential, secret_state) = secret_columns(&command.secret);
        let profile_id_arg = command.profile_id.as_bytes().as_slice();
        let name_arg = command.name.as_str();
        let provider_kind_arg = command.provider_kind.as_str();
        let model_arg = command.model.as_str();
        let base_url_arg = command.base_url.as_ref().map(BaseUrl::as_str);
        sqlx::query!(
            "INSERT INTO model_profiles (profile_id, name, provider_kind, model, base_url,
                max_output_tokens, context_window_tokens, temperature_milli, reasoning_effort,
                credential_ref, secret_state, created_by_kind, created_by_device, created_at,
                updated_by_kind, updated_by_device, updated_at, revision, change_seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?12, ?13, ?14,
                1, ?15)",
            profile_id_arg,
            name_arg,
            provider_kind_arg,
            model_arg,
            base_url_arg,
            params.max_output_tokens,
            params.context_window_tokens,
            params.temperature_milli,
            params.reasoning_effort,
            credential,
            secret_state,
            by.kind,
            by.device,
            at,
            seq,
        )
        .execute(&mut *tx)
        .await
        .sql_unique(
            ENTITY,
            &[
                ("model_profiles.name", "name"),
                ("model_profiles.profile_id", "profile_id"),
            ],
        )?;
        let profile = load_required(&mut tx, command.profile_id).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(profile)
    }

    pub(crate) async fn get_profile(&self, profile_id: ProfileId) -> StoreResult<ModelProfile> {
        let mut tx = self.begin_read().await?;
        load_required(&mut tx, profile_id).await
    }

    pub(crate) async fn list_credential_refs(&self) -> StoreResult<Vec<CredentialRef>> {
        let mut tx = self.begin_read().await?;
        sqlx::query_scalar!(
            r#"SELECT credential_ref AS "credential_ref!" FROM model_profiles
               WHERE credential_ref IS NOT NULL ORDER BY credential_ref"#
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?
        .into_iter()
        .map(|credential| CredentialRef::try_from(credential).stored(ENTITY, "credential_ref"))
        .collect()
    }

    pub(crate) async fn list_profiles(&self, limit: PageLimit) -> StoreResult<Vec<ProfileListing>> {
        let mut tx = self.begin_read().await?;
        let count = list_count(limit);
        select_profiles!("ORDER BY name LIMIT ?1", count)
            .fetch_all(&mut *tx)
            .await
            .sql(ENTITY)?
            .into_iter()
            .map(ProfileListing::try_from)
            .collect()
    }

    pub(crate) async fn remove_profile(
        &self,
        command: RemoveProfile,
        write: IdempotentWrite,
    ) -> StoreResult<Tombstone> {
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let profile_id = command.profile_id;
        load_required(&mut tx, profile_id).await?;
        usage(&mut tx, profile_id).await?.ensure_removable()?;
        let profile_id_arg = profile_id.as_bytes().as_slice();
        sqlx::query!(
            "DELETE FROM model_profiles WHERE profile_id = ?1",
            profile_id_arg,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        let tombstone = insert_tombstone(
            &mut tx,
            TombstoneTarget::Profile(profile_id),
            command.at,
            command.by,
        )
        .await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(tombstone)
    }

    pub(crate) async fn set_profile_credential(
        &self,
        command: SetProfileCredential,
        write: IdempotentWrite,
    ) -> StoreResult<ModelProfile> {
        ensure_own_credential(&command.credential, command.profile_id)?;
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let mut parts = load_required(&mut tx, command.profile_id)
            .await?
            .into_parts();
        parts.secret = SecretState::Set(command.credential);
        let profile = touched(parts, command.by, command.at, &mut tx).await?;
        store_changes(&mut tx, &profile).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(profile)
    }

    pub(crate) async fn update_profile(
        &self,
        command: UpdateProfile,
        write: IdempotentWrite,
    ) -> StoreResult<ModelProfile> {
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let current = load_required(&mut tx, command.profile_id).await?;
        current.ensure_revision(command.expected_revision)?;
        let mut parts = current.into_parts();
        if let Some(name) = command.name {
            parts.name = name;
        }
        if let Some(model) = command.model {
            parts.model = model;
        }
        if let Some(base_url) = command.base_url {
            parts.base_url = base_url;
        }
        if let Some(params) = command.params {
            parts.params = params;
        }
        let profile = touched(parts, command.by, command.at, &mut tx).await?;
        store_changes(&mut tx, &profile).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(profile)
    }
}

/// Returns whether a profile row exists.
pub(crate) async fn profile_exists(
    conn: &mut SqliteConnection,
    profile_id: ProfileId,
) -> StoreResult<bool> {
    let profile_id_arg = profile_id.as_bytes().as_slice();
    let found = sqlx::query_scalar!(
        r#"SELECT 1 AS "found!: i64" FROM model_profiles WHERE profile_id = ?1"#,
        profile_id_arg,
    )
    .fetch_optional(conn)
    .await
    .sql(ENTITY)?;
    Ok(found.is_some())
}

#[track_caller]
fn ensure_own_credential(credential: &CredentialRef, profile: ProfileId) -> StoreResult<()> {
    if *credential == CredentialRef::for_profile(profile) {
        Ok(())
    } else {
        Err(invalid(
            "credential_ref",
            "credential reference names another profile",
        ))
    }
}

async fn load_required(
    conn: &mut SqliteConnection,
    profile_id: ProfileId,
) -> StoreResult<ModelProfile> {
    let profile_id_arg = profile_id.as_bytes().as_slice();
    select_profiles!("WHERE profile_id = ?1", profile_id_arg)
        .fetch_optional(conn)
        .await
        .sql(ENTITY)?
        .ok_or_else(|| not_found(ENTITY))?
        .try_into()
}

fn secret_columns(secret: &SecretState) -> (Option<&str>, &'static str) {
    match secret {
        SecretState::None => (None, "none"),
        SecretState::Set(credential) => (Some(credential.as_str()), "set"),
    }
}

async fn store_changes(conn: &mut SqliteConnection, profile: &ModelProfile) -> StoreResult<()> {
    let parts = profile.parts();
    let params = ParamColumns::from(parts.params);
    let (credential, secret_state) = secret_columns(&parts.secret);
    let updated_by = ActorColumns::from(parts.updated_by);
    let updated_at = parts.updated_at.unix_millis();
    let revision = parts.revision.get();
    let change_seq = parts.change_seq.get();
    let profile_id_arg = parts.profile_id.as_bytes().as_slice();
    let name_arg = parts.name.as_str();
    let model_arg = parts.model.as_str();
    let base_url_arg = parts.base_url.as_ref().map(BaseUrl::as_str);
    sqlx::query!(
        "UPDATE model_profiles SET name = ?2, model = ?3, base_url = ?4, max_output_tokens = ?5,
            context_window_tokens = ?6, temperature_milli = ?7, reasoning_effort = ?8,
            credential_ref = ?9, secret_state = ?10, updated_by_kind = ?11,
            updated_by_device = ?12, updated_at = ?13, revision = ?14, change_seq = ?15
         WHERE profile_id = ?1",
        profile_id_arg,
        name_arg,
        model_arg,
        base_url_arg,
        params.max_output_tokens,
        params.context_window_tokens,
        params.temperature_milli,
        params.reasoning_effort,
        credential,
        secret_state,
        updated_by.kind,
        updated_by.device,
        updated_at,
        revision,
        change_seq,
    )
    .execute(conn)
    .await
    .sql_unique(ENTITY, &[("model_profiles.name", "name")])?;
    Ok(())
}

async fn touched(
    mut parts: ModelProfileParts,
    by: Actor,
    at: Timestamp,
    conn: &mut SqliteConnection,
) -> StoreResult<ModelProfile> {
    parts.updated_by = by;
    parts.updated_at = at;
    parts.revision = parts.revision.next()?;
    parts.change_seq = take_seq(conn).await?;
    ModelProfile::from_parts(parts)
}

async fn usage(conn: &mut SqliteConnection, profile_id: ProfileId) -> StoreResult<ProfileUsage> {
    let profile_id_arg = profile_id.as_bytes().as_slice();
    let sessions = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!: i64" FROM sessions WHERE default_profile_id = ?1"#,
        profile_id_arg,
    )
    .fetch_one(&mut *conn)
    .await
    .sql(CatalogEntity::Session)?;
    let master = load_master(conn).await?;
    let selected = |pick: fn(&catalog::MasterParts) -> Option<ProfileId>| {
        master
            .as_ref()
            .is_some_and(|master| pick(master.parts()) == Some(profile_id))
    };
    Ok(ProfileUsage {
        session_defaults: int_from(sessions, ENTITY, "used_by_sessions")?,
        is_master_default: selected(|parts| parts.default_profile),
        is_title_profile: selected(|parts| parts.title_profile),
    })
}
