//! Paired devices. Rows are never deleted, so revoked keys stay for audit.
use crate::prelude::*;

use catalog::{
    Device, DeviceName, DeviceParts, DeviceStaticPub, IdempotentWrite, NewDevice, PageLimit,
    RenameDevice, Revocation, RevokeDevice,
};
use id_base::{DeviceId, InviteId};

use crate::{
    columns::{
        ActorColumns, bytes_from, device_kind_from, device_kind_text, int_from,
        optional_actor_from, optional_time_from, time_from,
    },
    error::{corrupt, not_found},
    idempotency::record_write,
    master::take_seq,
    page::list_count,
};

const ENTITY: CatalogEntity = CatalogEntity::Device;

struct DeviceRow {
    change_seq: i64,
    device_id: Vec<u8>,
    kind: String,
    last_seen_at: Option<i64>,
    name: String,
    paired_at: i64,
    paired_via_invite: Option<Vec<u8>>,
    revoked_at: Option<i64>,
    revoked_by_device: Option<Vec<u8>>,
    revoked_by_kind: Option<String>,
    static_pub: Vec<u8>,
}

impl TryFrom<DeviceRow> for Device {
    type Error = catalog::Error;

    fn try_from(row: DeviceRow) -> StoreResult<Self> {
        let revoked_by = optional_actor_from(
            row.revoked_by_kind.as_deref(),
            row.revoked_by_device,
            ENTITY,
            "revoked_by",
        )?;
        let revoked_at = optional_time_from(row.revoked_at, ENTITY, "revoked_at")?;
        let revocation = match (revoked_at, revoked_by) {
            (Some(at), Some(by)) => Some(Revocation { at, by }),
            (None, None) => None,
            _ => return Err(corrupt(ENTITY, "revoked_at")),
        };
        let paired_via_invite = row
            .paired_via_invite
            .map(|invite| bytes_from(invite, ENTITY, "paired_via_invite").map(InviteId::from_bytes))
            .transpose()?;
        Self::from_parts(DeviceParts {
            device_id: DeviceId::from_bytes(bytes_from(row.device_id, ENTITY, "device_id")?),
            static_pub: DeviceStaticPub::from_bytes(bytes_from(
                row.static_pub,
                ENTITY,
                "static_pub",
            )?),
            name: DeviceName::try_from(row.name).stored(ENTITY, "name")?,
            kind: device_kind_from(&row.kind)?,
            paired_at: time_from(row.paired_at, ENTITY, "paired_at")?,
            paired_via_invite,
            last_seen_at: optional_time_from(row.last_seen_at, ENTITY, "last_seen_at")?,
            revocation,
            change_seq: ChangeSeq::try_from(row.change_seq).stored(ENTITY, "change_seq")?,
        })
    }
}

impl SqliteMasterStore {
    pub(crate) async fn get_device(&self, device_id: DeviceId) -> StoreResult<Device> {
        let mut tx = self.begin_read().await?;
        load_required(&mut tx, device_id).await
    }

    pub(crate) async fn list_devices(&self, limit: PageLimit) -> StoreResult<Vec<Device>> {
        let mut tx = self.begin_read().await?;
        let count = list_count(limit);
        sqlx::query_as!(
            DeviceRow,
            r#"SELECT device_id AS "device_id!", change_seq, kind, last_seen_at, name, paired_at,
                paired_via_invite, revoked_at, revoked_by_device, revoked_by_kind, static_pub
               FROM devices ORDER BY paired_at, device_id LIMIT ?1"#,
            count,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?
        .into_iter()
        .map(Device::try_from)
        .collect()
    }

    pub(crate) async fn rename_device(
        &self,
        command: RenameDevice,
        write: IdempotentWrite,
    ) -> StoreResult<Device> {
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let mut parts = load_required(&mut tx, command.device_id)
            .await?
            .into_parts();
        parts.name = command.name;
        parts.change_seq = take_seq(&mut tx).await?;
        let device = Device::from_parts(parts)?;
        store_changes(&mut tx, &device).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(device)
    }

    pub(crate) async fn revoke_device(
        &self,
        command: RevokeDevice,
        write: Option<IdempotentWrite>,
    ) -> StoreResult<Device> {
        let mut tx = self.begin_write().await?;
        if let Some(write) = &write {
            record_write(&mut tx, write).await?;
        }
        let current = load_required(&mut tx, command.device_id).await?;
        let active = active_devices(&mut tx).await?;
        current.ensure_revocable(active, command.origin)?;
        let device = if current.is_revoked() {
            current
        } else {
            let mut parts = current.into_parts();
            parts.revocation = Some(Revocation {
                at: command.at,
                by: command.by,
            });
            parts.change_seq = take_seq(&mut tx).await?;
            let device = Device::from_parts(parts)?;
            store_changes(&mut tx, &device).await?;
            device
        };
        tx.commit().await.sql(ENTITY)?;
        Ok(device)
    }

    pub(crate) async fn touch_device_last_seen(
        &self,
        device_id: DeviceId,
        at: Timestamp,
    ) -> StoreResult<()> {
        let mut tx = self.begin_write().await?;
        let mut parts = load_required(&mut tx, device_id).await?.into_parts();
        parts.last_seen_at = Some(at);
        parts.change_seq = take_seq(&mut tx).await?;
        store_changes(&mut tx, &Device::from_parts(parts)?).await?;
        tx.commit().await.sql(ENTITY)
    }
}

/// Inserts a device paired through `invite`.
pub(crate) async fn insert_paired(
    conn: &mut SqliteConnection,
    device: &NewDevice,
    invite: InviteId,
    at: Timestamp,
) -> StoreResult<Device> {
    let device_id = device.static_pub.device_id();
    let seq = take_seq(conn).await?.get();
    let paired_at = at.unix_millis();
    let device_id_arg = device_id.as_bytes().as_slice();
    let static_pub_arg = device.static_pub.as_bytes().as_slice();
    let name_arg = device.name.as_str();
    let kind_arg = device_kind_text(device.kind);
    let invite_arg = invite.as_bytes().as_slice();
    sqlx::query!(
        "INSERT INTO devices (device_id, static_pub, name, kind, paired_at, paired_via_invite,
            change_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        device_id_arg,
        static_pub_arg,
        name_arg,
        kind_arg,
        paired_at,
        invite_arg,
        seq,
    )
    .execute(&mut *conn)
    .await
    .sql_unique(
        ENTITY,
        &[
            ("devices.static_pub", "static_pub"),
            ("devices.device_id", "static_pub"),
        ],
    )?;
    load_required(conn, device_id).await
}

async fn active_devices(conn: &mut SqliteConnection) -> StoreResult<u32> {
    let count = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!: i64" FROM devices WHERE revoked_at IS NULL"#
    )
    .fetch_one(conn)
    .await
    .sql(ENTITY)?;
    int_from(count, ENTITY, "active device count")
}

async fn load_required(conn: &mut SqliteConnection, device_id: DeviceId) -> StoreResult<Device> {
    let device_id_arg = device_id.as_bytes().as_slice();
    sqlx::query_as!(
        DeviceRow,
        r#"SELECT device_id AS "device_id!", change_seq, kind, last_seen_at, name, paired_at,
            paired_via_invite, revoked_at, revoked_by_device, revoked_by_kind, static_pub
           FROM devices WHERE device_id = ?1"#,
        device_id_arg,
    )
    .fetch_optional(conn)
    .await
    .sql(ENTITY)?
    .ok_or_else(|| not_found(ENTITY))?
    .try_into()
}

async fn store_changes(conn: &mut SqliteConnection, device: &Device) -> StoreResult<()> {
    let parts = device.parts();
    let revoked_by = ActorColumns::from(parts.revocation.map(|revocation| revocation.by));
    let revoked_at = parts
        .revocation
        .map(|revocation| revocation.at.unix_millis());
    let last_seen_at = parts.last_seen_at.map(Timestamp::unix_millis);
    let change_seq = parts.change_seq.get();
    let device_id_arg = parts.device_id.as_bytes().as_slice();
    let name_arg = parts.name.as_str();
    sqlx::query!(
        "UPDATE devices SET name = ?2, last_seen_at = ?3, revoked_at = ?4, revoked_by_kind = ?5,
            revoked_by_device = ?6, change_seq = ?7
         WHERE device_id = ?1",
        device_id_arg,
        name_arg,
        last_seen_at,
        revoked_at,
        revoked_by.kind,
        revoked_by.device,
        change_seq,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}
