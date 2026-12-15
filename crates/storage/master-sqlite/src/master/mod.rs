//! The `master_metadata` singleton and the change counter.
use crate::prelude::*;

use catalog::{
    BootEpoch, FeedCursor, FeedPosition, MasterDisplayName, MasterMetadata, MasterParts,
    MasterProfileSelection, NewMaster, SessionDefaults, TombstoneFloor,
};
use id_base::{MasterId, ProfileId};

use crate::{
    columns::{
        backend_from, backend_text, bytes_from, mode_from, mode_text, permission_from,
        permission_text, time_from,
    },
    error::{conflict, not_found},
    profile::profile_exists,
};

const ENTITY: CatalogEntity = CatalogEntity::Master;

struct MasterRow {
    boot_epoch: i64,
    created_at: i64,
    default_profile_id: Option<Vec<u8>>,
    default_mode: String,
    default_edit: String,
    default_run_commands: String,
    display_name: String,
    key_store_backend: String,
    master_id: Vec<u8>,
    master_static_pub: Vec<u8>,
    title_profile_id: Option<Vec<u8>>,
    tombstone_floor: i64,
}

impl TryFrom<MasterRow> for MasterMetadata {
    type Error = catalog::Error;

    fn try_from(row: MasterRow) -> StoreResult<Self> {
        let profile = |value: Option<Vec<u8>>, detail| -> StoreResult<Option<ProfileId>> {
            value
                .map(|bytes| bytes_from(bytes, ENTITY, detail).map(ProfileId::from_bytes))
                .transpose()
        };
        Self::from_parts(MasterParts {
            master_id: MasterId::from_bytes(bytes_from(row.master_id, ENTITY, "master_id")?),
            static_pub: bytes_from(row.master_static_pub, ENTITY, "master_static_pub")?,
            key_store_backend: backend_from(&row.key_store_backend)?,
            display_name: MasterDisplayName::try_from(row.display_name)
                .stored(ENTITY, "display_name")?,
            created_at: time_from(row.created_at, ENTITY, "created_at")?,
            boot_epoch: BootEpoch::try_from(row.boot_epoch).stored(ENTITY, "boot_epoch")?,
            tombstone_floor: TombstoneFloor::try_from(row.tombstone_floor)
                .stored(ENTITY, "tombstone_floor")?,
            defaults: SessionDefaults {
                mode: mode_from(&row.default_mode)?,
                default_profile: profile(row.default_profile_id, "default_profile_id")?,
                edit: permission_from(&row.default_edit)?,
                run_commands: permission_from(&row.default_run_commands)?,
            },
            title_profile: profile(row.title_profile_id, "title_profile_id")?,
        })
    }
}

impl SqliteMasterStore {
    pub(crate) async fn begin_boot(&self) -> StoreResult<BootEpoch> {
        let mut tx = self.begin_write().await?;
        let epoch = sqlx::query_scalar!(
            r#"UPDATE master_metadata SET boot_epoch = boot_epoch + 1 WHERE singleton = 1
               RETURNING boot_epoch AS "boot_epoch!: i64""#
        )
        .fetch_optional(&mut *tx)
        .await
        .sql(ENTITY)?
        .ok_or_else(|| not_found(ENTITY))?;
        tx.commit().await.sql(ENTITY)?;
        BootEpoch::try_from(epoch).stored(ENTITY, "boot_epoch")
    }

    pub(crate) async fn feed_position(&self) -> StoreResult<FeedPosition> {
        let mut tx = self.begin_read().await?;
        position(&mut tx).await?.ok_or_else(|| not_found(ENTITY))
    }

    pub(crate) async fn initialize_master(&self, new: NewMaster) -> StoreResult<MasterMetadata> {
        let mut tx = self.begin_write().await?;
        let master_id = MasterId::from_static_pub(&new.static_pub);
        let created_at = new.created_at.unix_millis();
        let master_id_arg = master_id.as_bytes().as_slice();
        let static_pub_arg = new.static_pub.as_slice();
        let key_store_backend_arg = backend_text(new.key_store_backend);
        let display_name_arg = new.display_name.as_str();
        let inserted = sqlx::query!(
            "INSERT INTO master_metadata (singleton, master_id, master_static_pub, identity_alias,
                key_store_backend, display_name, created_at, boot_epoch, next_change_seq)
             VALUES (1, ?1, ?2, 'master-identity', ?3, ?4, ?5, 0, 1)
             ON CONFLICT (singleton) DO NOTHING",
            master_id_arg,
            static_pub_arg,
            key_store_backend_arg,
            display_name_arg,
            created_at,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        if inserted.rows_affected() == 0 {
            return Err(conflict(
                ENTITY,
                "master_id",
                "master is already initialized",
            ));
        }
        let master = load_required(&mut tx).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(master)
    }

    pub(crate) async fn load_master(&self) -> StoreResult<Option<MasterMetadata>> {
        let mut tx = self.begin_read().await?;
        load(&mut tx).await
    }

    pub(crate) async fn set_master_profiles(
        &self,
        selection: MasterProfileSelection,
    ) -> StoreResult<MasterMetadata> {
        let mut tx = self.begin_write().await?;
        for profile in [selection.default_profile, selection.title_profile]
            .into_iter()
            .flatten()
        {
            if !profile_exists(&mut tx, profile).await? {
                return Err(not_found(CatalogEntity::Profile));
            }
        }
        let default_profile = selection.default_profile.map(ProfileId::into_bytes);
        let title_profile = selection.title_profile.map(ProfileId::into_bytes);
        let default_profile = default_profile.as_ref().map(<[u8; 16]>::as_slice);
        let title_profile = title_profile.as_ref().map(<[u8; 16]>::as_slice);
        let updated = sqlx::query!(
            "UPDATE master_metadata SET default_profile_id = ?1, title_profile_id = ?2
             WHERE singleton = 1",
            default_profile,
            title_profile,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        if updated.rows_affected() == 0 {
            return Err(not_found(ENTITY));
        }
        let master = load_required(&mut tx).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(master)
    }

    pub(crate) async fn set_session_defaults(
        &self,
        defaults: SessionDefaults,
    ) -> StoreResult<MasterMetadata> {
        let mut tx = self.begin_write().await?;
        if let Some(profile) = defaults.default_profile
            && !profile_exists(&mut tx, profile).await?
        {
            return Err(not_found(CatalogEntity::Profile));
        }
        let default_profile = defaults.default_profile.map(ProfileId::into_bytes);
        let default_profile = default_profile.as_ref().map(<[u8; 16]>::as_slice);
        let mode = mode_text(defaults.mode);
        let edit = permission_text(defaults.edit);
        let run_commands = permission_text(defaults.run_commands);
        let updated = sqlx::query!(
            "UPDATE master_metadata SET default_profile_id = ?1, default_mode = ?2,
                default_edit = ?3, default_run_commands = ?4
             WHERE singleton = 1",
            default_profile,
            mode,
            edit,
            run_commands,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        if updated.rows_affected() == 0 {
            return Err(not_found(ENTITY));
        }
        let master = load_required(&mut tx).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(master)
    }
}

/// Reads the singleton.
pub(crate) async fn load(conn: &mut SqliteConnection) -> StoreResult<Option<MasterMetadata>> {
    sqlx::query_as!(
        MasterRow,
        "SELECT boot_epoch, created_at, default_profile_id, default_mode, default_edit,
            default_run_commands, display_name, key_store_backend, master_id, master_static_pub, title_profile_id, tombstone_floor
         FROM master_metadata WHERE singleton = 1"
    )
    .fetch_optional(conn)
    .await
    .sql(ENTITY)?
    .map(MasterMetadata::try_from)
    .transpose()
}

/// Reads the seq the next [`take_seq`] will return, without consuming it.
pub(crate) async fn peek_seq(conn: &mut SqliteConnection) -> StoreResult<ChangeSeq> {
    let next =
        sqlx::query_scalar!("SELECT next_change_seq FROM master_metadata WHERE singleton = 1")
            .fetch_optional(conn)
            .await
            .sql(ENTITY)?
            .ok_or_else(|| not_found(ENTITY))?;
    ChangeSeq::try_from(next).stored(ENTITY, "next_change_seq")
}

/// Reads the floor and head; `None` before the singleton exists.
pub(crate) async fn position(conn: &mut SqliteConnection) -> StoreResult<Option<FeedPosition>> {
    let row = sqlx::query!(
        r#"SELECT tombstone_floor, next_change_seq - 1 AS "head!: i64"
           FROM master_metadata WHERE singleton = 1"#
    )
    .fetch_optional(conn)
    .await
    .sql(ENTITY)?;
    row.map(|row| {
        Ok(FeedPosition::new(
            TombstoneFloor::try_from(row.tombstone_floor).stored(ENTITY, "tombstone_floor")?,
            FeedCursor::try_from(row.head).stored(ENTITY, "next_change_seq")?,
        ))
    })
    .transpose()
}

/// Consumes the next seq of the master-wide counter.
pub(crate) async fn take_seq(conn: &mut SqliteConnection) -> StoreResult<ChangeSeq> {
    let seq = sqlx::query_scalar!(
        r#"UPDATE master_metadata SET next_change_seq = next_change_seq + 1 WHERE singleton = 1
           RETURNING next_change_seq - 1 AS "seq!: i64""#
    )
    .fetch_optional(conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(|| not_found(ENTITY))?;
    ChangeSeq::try_from(seq).stored(ENTITY, "next_change_seq")
}

async fn load_required(conn: &mut SqliteConnection) -> StoreResult<MasterMetadata> {
    load(conn).await?.ok_or_else(|| not_found(ENTITY))
}
