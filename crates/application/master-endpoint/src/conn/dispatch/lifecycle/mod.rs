//! Session lifecycle requests: archive, unarchive, delete and title search.
use crate::prelude::*;

use catalog::{PageLimit, SessionFilter, TitleSearchQuery};
use protocol::{Kind, ServerBody, SessionDeleted, SessionPage, SessionUpdated, WireError};

use super::{archived, failed};
use crate::{
    conn::Conn,
    wire::{errors::malformed_request, outbound},
};

/// Longest search query on the wire, in bytes (S3-2 §3.3).
const MAX_QUERY: usize = 200;
/// Most results one search returns (S3-2 §3.3).
const MAX_SEARCH_LIMIT: u16 = 100;

pub(super) async fn archive(
    conn: &Conn,
    body: &protocol::ArchiveSession,
) -> Result<ServerBody, WireError> {
    let outcome = conn
        .shared
        .runtime
        .archive_session(body.session_id, conn.catalog_actor(), body.idempotency_key)
        .await
        .map_err(failed(conn, Kind::ARCHIVE_SESSION))?;
    Ok(ServerBody::SessionUpdated(SessionUpdated {
        session: outbound::session_summary(&outcome.value),
        replayed: outbound::replayed(outcome.replayed),
    }))
}

pub(super) async fn unarchive(
    conn: &Conn,
    body: &protocol::UnarchiveSession,
) -> Result<ServerBody, WireError> {
    let outcome = conn
        .shared
        .runtime
        .unarchive_session(body.session_id, conn.catalog_actor(), body.idempotency_key)
        .await
        .map_err(failed(conn, Kind::UNARCHIVE_SESSION))?;
    Ok(ServerBody::SessionUpdated(SessionUpdated {
        session: outbound::session_summary(&outcome.value),
        replayed: outbound::replayed(outcome.replayed),
    }))
}

pub(super) async fn delete(
    conn: &Conn,
    body: &protocol::DeleteSession,
) -> Result<ServerBody, WireError> {
    let outcome = conn
        .shared
        .runtime
        .delete_session(body.session_id, conn.catalog_actor(), body.idempotency_key)
        .await
        .map_err(failed(conn, Kind::DELETE_SESSION))?;
    Ok(ServerBody::SessionDeleted(SessionDeleted {
        session_id: outcome.value,
        replayed: outbound::replayed(outcome.replayed),
    }))
}

pub(super) async fn search(
    conn: &Conn,
    body: &protocol::SearchSessions,
) -> Result<ServerBody, WireError> {
    if body.query.is_empty() || body.query.len() > MAX_QUERY {
        return Err(malformed_request("query"));
    }
    if body.limit == 0 || body.limit > MAX_SEARCH_LIMIT {
        return Err(malformed_request("limit"));
    }
    let query = TitleSearchQuery::try_from(body.query.as_str())
        .map_err(|_rejected| malformed_request("query"))?;
    let limit = PageLimit::try_from(body.limit).map_err(|_rejected| malformed_request("limit"))?;
    let filter = SessionFilter {
        project: body.project_id,
        archived: archived(body.include_archived),
    };
    let found = conn
        .shared
        .runtime
        .search_sessions(query, filter, limit)
        .await
        .map_err(failed(conn, Kind::SEARCH_SESSIONS))?;
    let mut page = SessionPage {
        sessions: found.iter().map(outbound::session_summary).collect(),
        next: None,
    };
    while !super::fits(conn, ServerBody::SessionPage(page.clone())) && page.sessions.len() > 1 {
        page.sessions.truncate(page.sessions.len() / 2);
    }
    Ok(ServerBody::SessionPage(page))
}
