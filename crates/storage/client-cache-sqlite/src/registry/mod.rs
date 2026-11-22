//! The `masters` table: the registry, kept across cache rebuilds.
use crate::prelude::*;

use client_state::{MasterState, RegistryRecord};
use id_base::{DeviceId, MasterId};

use crate::columns::{
    array_from, id_from, master_from, master_state_from, master_state_text, time_from,
};
use crate::error::{conflict, corrupt, invalid};

const MAX_LABEL_BYTES: usize = 64;
const MAX_ENDPOINTS: usize = 8;
const MAX_ENDPOINT_BYTES: usize = 512;
const MAX_ALIAS_BYTES: usize = 128;
const ENDPOINT_SEPARATOR: &str = "\n";

struct MasterRow {
    master_id: Vec<u8>,
    master_static_pub: Vec<u8>,
    label: String,
    endpoints: String,
    credential_alias: String,
    device_id: Vec<u8>,
    auto_connect: i64,
    state: String,
    added_at: i64,
    last_ready_at: Option<i64>,
}

impl TryFrom<MasterRow> for RegistryRecord {
    type Error = Error;

    fn try_from(row: MasterRow) -> Result<Self, Error> {
        let record = Self {
            master_key: array_from(&row.master_static_pub, "master_static_pub")?,
            label: row.label,
            endpoints: row
                .endpoints
                .split(ENDPOINT_SEPARATOR)
                .map(String::from)
                .collect(),
            credential_alias: row.credential_alias,
            device_id: id_from::<DeviceId>(&row.device_id, "device_id")?,
            auto_connect: match row.auto_connect {
                0 => false,
                1 => true,
                _ => return Err(corrupt("auto_connect")),
            },
            state: master_state_from(&row.state)?,
            added_at: time_from(row.added_at, "added_at")?,
            last_ready_at: row
                .last_ready_at
                .map(|at| time_from(at, "last_ready_at"))
                .transpose()?,
        };
        // The id is a fingerprint of the pinned key; a mismatch means tampering.
        if master_from(&row.master_id)? != record.master_id() {
            return Err(corrupt("master_id"));
        }
        validate(&record).stored("masters row")?;
        Ok(record)
    }
}

/// Every registered master, oldest first.
pub(crate) async fn all(conn: &mut SqliteConnection) -> Result<Vec<RegistryRecord>, Error> {
    let rows = sqlx::query_as!(
        MasterRow,
        r#"SELECT master_id AS "master_id!", master_static_pub, label, endpoints,
            credential_alias, device_id, auto_connect, state, added_at, last_ready_at
           FROM masters ORDER BY added_at, master_id"#
    )
    .fetch_all(&mut *conn)
    .await
    .sql()?;
    rows.into_iter().map(RegistryRecord::try_from).collect()
}

/// Inserts the master or replaces every column of its entry.
pub(crate) async fn upsert(
    conn: &mut SqliteConnection,
    record: &RegistryRecord,
) -> Result<(), Error> {
    validate(record)?;
    let master_id = record.master_id().into_bytes().to_vec();
    let static_pub = record.master_key.to_vec();
    let endpoints = record.endpoints.join(ENDPOINT_SEPARATOR);
    let device_id = record.device_id.into_bytes().to_vec();
    let auto_connect = i64::from(record.auto_connect);
    let state = master_state_text(record.state);
    let added_at = record.added_at.unix_millis();
    let last_ready_at = record.last_ready_at.map(Timestamp::unix_millis);
    sqlx::query!(
        "INSERT INTO masters (master_id, master_static_pub, label, endpoints, credential_alias,
            device_id, auto_connect, state, added_at, last_ready_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (master_id) DO UPDATE SET
            label = excluded.label, endpoints = excluded.endpoints,
            credential_alias = excluded.credential_alias, device_id = excluded.device_id,
            auto_connect = excluded.auto_connect, state = excluded.state,
            added_at = excluded.added_at, last_ready_at = excluded.last_ready_at",
        master_id,
        static_pub,
        record.label,
        endpoints,
        record.credential_alias,
        device_id,
        auto_connect,
        state,
        added_at,
        last_ready_at,
    )
    .execute(&mut *conn)
    .await
    .sql_unique("another master uses this credential alias")?;
    Ok(())
}

pub(crate) async fn record_ready(
    conn: &mut SqliteConnection,
    master: MasterId,
    at: Timestamp,
) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    let at = at.unix_millis();
    let done = sqlx::query!(
        "UPDATE masters SET last_ready_at = ?1 WHERE master_id = ?2",
        at,
        master_id
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    if done.rows_affected() == 0 {
        return Err(conflict("master is not registered"));
    }
    Ok(())
}

/// Marks the master revoked; the caller purges its data in the same transaction.
pub(crate) async fn mark_revoked(
    conn: &mut SqliteConnection,
    master: MasterId,
) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    let state = master_state_text(MasterState::Revoked);
    let done = sqlx::query!(
        "UPDATE masters SET state = ?1 WHERE master_id = ?2",
        state,
        master_id
    )
    .execute(&mut *conn)
    .await
    .sql()?;
    if done.rows_affected() == 0 {
        return Err(conflict("master is not registered"));
    }
    Ok(())
}

/// Deletes the master; foreign keys remove its cache and outbox.
pub(crate) async fn remove(conn: &mut SqliteConnection, master: MasterId) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    sqlx::query!("DELETE FROM masters WHERE master_id = ?1", master_id)
        .execute(&mut *conn)
        .await
        .sql()?;
    Ok(())
}

/// Fails with `Conflict` unless the master is registered and active.
pub(crate) async fn require_active(
    conn: &mut SqliteConnection,
    master: MasterId,
) -> Result<(), Error> {
    let master_id = master.into_bytes().to_vec();
    let state = sqlx::query_scalar!("SELECT state FROM masters WHERE master_id = ?1", master_id)
        .fetch_optional(&mut *conn)
        .await
        .sql()?;
    match state.as_deref().map(master_state_from).transpose()? {
        None => Err(conflict("master is not registered")),
        Some(MasterState::Revoked) => Err(conflict("master is revoked")),
        Some(MasterState::Active) => Ok(()),
    }
}

fn validate(record: &RegistryRecord) -> Result<(), Error> {
    if record.label.is_empty() || record.label.len() > MAX_LABEL_BYTES {
        return Err(invalid("label", "label must be 1 to 64 bytes"));
    }
    if record.endpoints.is_empty() || record.endpoints.len() > MAX_ENDPOINTS {
        return Err(invalid("endpoints", "a master needs 1 to 8 endpoints"));
    }
    let bad_endpoint = |endpoint: &String| {
        endpoint.is_empty()
            || endpoint.len() > MAX_ENDPOINT_BYTES
            || endpoint.chars().any(char::is_control)
    };
    if record.endpoints.iter().any(bad_endpoint) {
        return Err(invalid(
            "endpoints",
            "endpoint is empty, too long or has a control character",
        ));
    }
    if record.credential_alias.is_empty() || record.credential_alias.len() > MAX_ALIAS_BYTES {
        return Err(invalid(
            "credential_alias",
            "credential alias must be 1 to 128 bytes",
        ));
    }
    Ok(())
}
