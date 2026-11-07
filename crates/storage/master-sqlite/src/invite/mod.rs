//! Pairing invites. Only the salted hash is stored, never a plaintext code.
use crate::prelude::*;

use catalog::{
    CancelInvite, IdempotentWrite, Invite, InviteAttempts, InviteCodeHash, InviteCodeSalt,
    InviteLabel, InviteParts, InviteRejection, InviteState, NewInvite, PageLimit, RedeemInvite,
    RedeemOutcome, ensure_invite_capacity,
};
use id_base::{DeviceId, InviteId};

use crate::{
    columns::{ActorColumns, actor_from, bytes_from, int_from, optional_time_from, time_from},
    device::insert_paired,
    error::{conflict, corrupt, not_found},
    idempotency::record_write,
    page::list_count,
};

const ENTITY: CatalogEntity = CatalogEntity::Invite;

struct InviteRow {
    attempts_left: i64,
    code_hash: Vec<u8>,
    code_salt: Vec<u8>,
    created_at: i64,
    created_by_device: Option<Vec<u8>>,
    created_by_kind: String,
    expires_at: i64,
    invite_id: Vec<u8>,
    label: String,
    state: String,
    used_at: Option<i64>,
    used_by_device: Option<Vec<u8>>,
}

struct StateColumns {
    state: &'static str,
    used_at: Option<i64>,
    used_by_device: Option<Vec<u8>>,
}

impl TryFrom<InviteRow> for Invite {
    type Error = catalog::Error;

    fn try_from(row: InviteRow) -> StoreResult<Self> {
        let used_at = optional_time_from(row.used_at, ENTITY, "used_at")?;
        let state = match (row.state.as_str(), used_at, row.used_by_device) {
            ("open", None, None) => InviteState::Open,
            ("exhausted", None, None) => InviteState::Exhausted,
            ("cancelled", None, None) => InviteState::Cancelled,
            ("used", Some(at), Some(device)) => InviteState::Used {
                at,
                device: DeviceId::from_bytes(bytes_from(device, ENTITY, "used_by_device")?),
            },
            _ => return Err(corrupt(ENTITY, "state")),
        };
        let attempts: u8 = int_from(row.attempts_left, ENTITY, "attempts_left")?;
        Self::from_parts(InviteParts {
            invite_id: InviteId::from_bytes(bytes_from(row.invite_id, ENTITY, "invite_id")?),
            salt: InviteCodeSalt::from_bytes(bytes_from(row.code_salt, ENTITY, "code_salt")?),
            code_hash: InviteCodeHash::from_bytes(bytes_from(row.code_hash, ENTITY, "code_hash")?),
            label: InviteLabel::try_from(row.label).stored(ENTITY, "label")?,
            created_by: actor_from(
                &row.created_by_kind,
                row.created_by_device,
                ENTITY,
                "created_by",
            )?,
            created_at: time_from(row.created_at, ENTITY, "created_at")?,
            expires_at: time_from(row.expires_at, ENTITY, "expires_at")?,
            attempts_left: InviteAttempts::try_from(attempts).stored(ENTITY, "attempts_left")?,
            state,
        })
    }
}

impl From<InviteState> for StateColumns {
    fn from(state: InviteState) -> Self {
        match state {
            InviteState::Open => Self::unused("open"),
            InviteState::Exhausted => Self::unused("exhausted"),
            InviteState::Cancelled => Self::unused("cancelled"),
            InviteState::Used { at, device } => Self {
                state: "used",
                used_at: Some(at.unix_millis()),
                used_by_device: Some(device.as_bytes().to_vec()),
            },
        }
    }
}

impl StateColumns {
    const fn unused(state: &'static str) -> Self {
        Self {
            state,
            used_at: None,
            used_by_device: None,
        }
    }
}

impl SqliteMasterStore {
    pub(crate) async fn cancel_invite(
        &self,
        command: CancelInvite,
        write: IdempotentWrite,
    ) -> StoreResult<Invite> {
        let mut tx = self.begin_write().await?;
        record_write(&mut tx, &write).await?;
        let mut invite = load(&mut tx, command.invite_id)
            .await?
            .ok_or_else(|| not_found(ENTITY))?;
        invite.cancel(command.at);
        store_progress(&mut tx, &invite).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(invite)
    }

    pub(crate) async fn create_invite(
        &self,
        new: NewInvite,
        write: Option<IdempotentWrite>,
    ) -> StoreResult<Invite> {
        let mut tx = self.begin_write().await?;
        if let Some(write) = &write {
            record_write(&mut tx, write).await?;
        }
        let open = open_unexpired(&mut tx, new.created_at).await?;
        ensure_invite_capacity(open)?;
        if load(&mut tx, new.invite_id).await?.is_some() {
            return Err(conflict(ENTITY, "invite_id", "invite id is already taken"));
        }
        let invite = Invite::create(new)?;
        insert(&mut tx, &invite).await?;
        tx.commit().await.sql(ENTITY)?;
        Ok(invite)
    }

    pub(crate) async fn get_invite(&self, invite_id: InviteId) -> StoreResult<Invite> {
        let mut tx = self.begin_read().await?;
        load(&mut tx, invite_id)
            .await?
            .ok_or_else(|| not_found(ENTITY))
    }

    pub(crate) async fn list_invites(&self, limit: PageLimit) -> StoreResult<Vec<Invite>> {
        let mut tx = self.begin_read().await?;
        let count = list_count(limit);
        sqlx::query_as!(
            InviteRow,
            r#"SELECT invite_id AS "invite_id!", attempts_left, code_hash, code_salt, created_at,
                created_by_device, created_by_kind, expires_at, label, state, used_at,
                used_by_device
               FROM invites ORDER BY created_at DESC, invite_id LIMIT ?1"#,
            count,
        )
        .fetch_all(&mut *tx)
        .await
        .sql(ENTITY)?
        .into_iter()
        .map(Invite::try_from)
        .collect()
    }

    pub(crate) async fn prune_invites(&self, expired_before: Timestamp) -> StoreResult<u64> {
        let mut tx = self.begin_write().await?;
        let before = expired_before.unix_millis();
        let deleted = sqlx::query!(
            "DELETE FROM invites WHERE state <> 'used' AND expires_at < ?1",
            before,
        )
        .execute(&mut *tx)
        .await
        .sql(ENTITY)?;
        tx.commit().await.sql(ENTITY)?;
        Ok(deleted.rows_affected())
    }

    pub(crate) async fn redeem_invite(&self, command: RedeemInvite) -> StoreResult<RedeemOutcome> {
        let mut tx = self.begin_write().await?;
        let mut invite = load(&mut tx, command.invite_id)
            .await?
            .ok_or_else(|| not_found(ENTITY))?;
        let device_id = command.device.static_pub.device_id();
        let outcome = match invite.redeem(&command.presented, device_id, command.at) {
            Ok(()) => {
                let device =
                    insert_paired(&mut tx, &command.device, command.invite_id, command.at).await?;
                store_progress(&mut tx, &invite).await?;
                RedeemOutcome::Paired(device)
            }
            Err(rejection @ InviteRejection::WrongCode) => {
                store_progress(&mut tx, &invite).await?;
                RedeemOutcome::Rejected(rejection)
            }
            Err(rejection) => RedeemOutcome::Rejected(rejection),
        };
        tx.commit().await.sql(ENTITY)?;
        Ok(outcome)
    }
}

async fn insert(conn: &mut SqliteConnection, invite: &Invite) -> StoreResult<()> {
    let parts = invite.parts();
    let created_by = ActorColumns::from(parts.created_by);
    let state = StateColumns::from(parts.state);
    let created_at = parts.created_at.unix_millis();
    let expires_at = parts.expires_at.unix_millis();
    let attempts = i64::from(parts.attempts_left.get());
    let invite_id_arg = parts.invite_id.as_bytes().as_slice();
    let salt_arg = parts.salt.as_bytes().as_slice();
    let code_hash_arg = parts.code_hash.as_bytes().as_slice();
    let label_arg = parts.label.as_str();
    sqlx::query!(
        "INSERT INTO invites (invite_id, code_salt, code_hash, label, created_by_kind,
            created_by_device, created_at, expires_at, attempts_left, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        invite_id_arg,
        salt_arg,
        code_hash_arg,
        label_arg,
        created_by.kind,
        created_by.device,
        created_at,
        expires_at,
        attempts,
        state.state,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}

async fn load(conn: &mut SqliteConnection, invite_id: InviteId) -> StoreResult<Option<Invite>> {
    let invite_id_arg = invite_id.as_bytes().as_slice();
    sqlx::query_as!(
        InviteRow,
        r#"SELECT invite_id AS "invite_id!", attempts_left, code_hash, code_salt, created_at,
            created_by_device, created_by_kind, expires_at, label, state, used_at, used_by_device
           FROM invites WHERE invite_id = ?1"#,
        invite_id_arg,
    )
    .fetch_optional(conn)
    .await
    .sql(ENTITY)?
    .map(Invite::try_from)
    .transpose()
}

async fn open_unexpired(conn: &mut SqliteConnection, at: Timestamp) -> StoreResult<u32> {
    let at = at.unix_millis();
    let count = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!: i64" FROM invites WHERE state = 'open' AND expires_at > ?1"#,
        at,
    )
    .fetch_one(conn)
    .await
    .sql(ENTITY)?;
    int_from(count, ENTITY, "open invite count")
}

async fn store_progress(conn: &mut SqliteConnection, invite: &Invite) -> StoreResult<()> {
    let parts = invite.parts();
    let state = StateColumns::from(parts.state);
    let attempts = i64::from(parts.attempts_left.get());
    let invite_id_arg = parts.invite_id.as_bytes().as_slice();
    sqlx::query!(
        "UPDATE invites SET attempts_left = ?2, state = ?3, used_at = ?4, used_by_device = ?5
         WHERE invite_id = ?1",
        invite_id_arg,
        attempts,
        state.state,
        state.used_at,
        state.used_by_device,
    )
    .execute(conn)
    .await
    .sql(ENTITY)?;
    Ok(())
}
