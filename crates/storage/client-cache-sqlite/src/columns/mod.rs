//! Conversions between SQL columns and port values (S3-3 §0).
use crate::prelude::*;

use client_state::view::OutboxState;
use client_state::{CatalogKey, CursorScope, MasterState};
use id_base::{IdempotencyKey, MasterId, SessionId};

use crate::error::{corrupt, invalid};

/// Reads a fixed-length id column.
pub(crate) fn id_from<T>(bytes: &[u8], detail: &'static str) -> Result<T, Error>
where
    T: for<'a> TryFrom<&'a [u8], Error = id_base::Error>,
{
    T::try_from(bytes).stored(detail)
}

pub(crate) fn master_from(bytes: &[u8]) -> Result<MasterId, Error> {
    id_from(bytes, "master_id")
}

pub(crate) fn session_from(bytes: &[u8]) -> Result<SessionId, Error> {
    id_from(bytes, "session_id")
}

pub(crate) fn key_from(bytes: &[u8]) -> Result<IdempotencyKey, Error> {
    id_from(bytes, "idempotency_key")
}

/// Reads a 32-byte column.
pub(crate) fn array_from(bytes: &[u8], detail: &'static str) -> Result<[u8; 32], Error> {
    <[u8; 32]>::try_from(bytes).stored(detail)
}

pub(crate) fn time_from(millis: i64, detail: &'static str) -> Result<Timestamp, Error> {
    Timestamp::from_unix_millis(millis).stored(detail)
}

pub(crate) fn u64_from(value: i64, detail: &'static str) -> Result<u64, Error> {
    u64::try_from(value).stored(detail)
}

pub(crate) fn u32_from(value: i64, detail: &'static str) -> Result<u32, Error> {
    u32::try_from(value).stored(detail)
}

/// Converts a value for an `INTEGER` column, rejecting values above `i64::MAX`.
pub(crate) fn int(value: u64, field: &'static str) -> Result<i64, Error> {
    i64::try_from(value).map_err(|error| {
        client_cache_err!(
            Invalid { field },
            "value does not fit the client database",
            error
        )
    })
}

/// Checks a byte length bound.
pub(crate) fn bounded(len: usize, max: usize, field: &'static str) -> Result<(), Error> {
    if len > max {
        return Err(invalid(field, "value is too large"));
    }
    Ok(())
}

/// The current wall-clock time.
pub(crate) fn now() -> Result<Timestamp, Error> {
    Timestamp::now().map_err(|error| client_cache_err!(Clock, "system clock is unusable", error))
}

/// Generates the one text mapping of a SQL enum column.
macro_rules! text_enum {
    ($to:ident, $from:ident, $ty:ty, $detail:literal, { $($variant:path => $text:literal),+ $(,)? }) => {
        pub(crate) const fn $to(value: $ty) -> &'static str {
            match value {
                $($variant => $text),+
            }
        }

        #[track_caller]
        pub(crate) fn $from(text: &str) -> Result<$ty, Error> {
            match text {
                $($text => Ok($variant),)+
                _ => Err(corrupt($detail)),
            }
        }
    };
}

text_enum!(master_state_text, master_state_from, MasterState, "state", {
    MasterState::Active => "active",
    MasterState::Revoked => "revoked",
});
text_enum!(outbox_state_text, outbox_state_from, OutboxState, "outbox state", {
    OutboxState::Pending => "pending",
    OutboxState::Sent => "sent",
    OutboxState::Uncertain => "uncertain",
    OutboxState::Conflict => "conflict",
});

/// `(scope, session_id)` columns of a cursor; the session is empty for master-wide feeds.
pub(crate) fn cursor_columns(scope: CursorScope) -> (&'static str, Vec<u8>) {
    match scope {
        CursorScope::Projects => ("projects", Vec::new()),
        CursorScope::Sessions => ("sessions", Vec::new()),
        CursorScope::Profiles => ("profiles", Vec::new()),
        CursorScope::Attention => ("attention", Vec::new()),
        CursorScope::Queue(session) => ("queue", session.as_bytes().to_vec()),
    }
}

pub(crate) fn cursor_scope_from(scope: &str, session: &[u8]) -> Result<CursorScope, Error> {
    let master_wide = |scope| {
        if session.is_empty() {
            Ok(scope)
        } else {
            Err(corrupt("cursor session_id"))
        }
    };
    match scope {
        "projects" => master_wide(CursorScope::Projects),
        "sessions" => master_wide(CursorScope::Sessions),
        "profiles" => master_wide(CursorScope::Profiles),
        "attention" => master_wide(CursorScope::Attention),
        "queue" => session_from(session).map(CursorScope::Queue),
        _ => Err(corrupt("cursor scope")),
    }
}

/// `(scope, entity_id)` columns of a catalog row.
pub(crate) fn catalog_columns(key: CatalogKey) -> (&'static str, [u8; 16]) {
    match key {
        CatalogKey::Project(id) => ("project", id.into_bytes()),
        CatalogKey::Session(id) => ("session", id.into_bytes()),
        CatalogKey::Profile(id) => ("profile", id.into_bytes()),
        CatalogKey::Attention(id) => ("attention", id.into_bytes()),
    }
}

pub(crate) fn catalog_key_from(scope: &str, entity: &[u8]) -> Result<CatalogKey, Error> {
    const DETAIL: &str = "entity_id";
    match scope {
        "project" => id_from(entity, DETAIL).map(CatalogKey::Project),
        "session" => id_from(entity, DETAIL).map(CatalogKey::Session),
        "profile" => id_from(entity, DETAIL).map(CatalogKey::Profile),
        "attention" => id_from(entity, DETAIL).map(CatalogKey::Attention),
        _ => Err(corrupt("catalog scope")),
    }
}
