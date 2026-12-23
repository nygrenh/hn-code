//! Indexed session reads: script parents, their children, the running script and exact arguments.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{
    ChildCursorW, ChildrenPage, Kind, ReadChildren, ReadOpenScript, ReadScripts, ReadToolArgs,
    ScriptCursorW, ScriptsPage, ServerBody, ToolArgsOf, ToolOriginW, WireError,
};

use super::{failed, fits};
use crate::{
    conn::Conn,
    wire::{errors::malformed_request, inbound, outbound},
};

pub(super) async fn children(conn: &Conn, body: &ReadChildren) -> Result<ServerBody, WireError> {
    let page = conn
        .shared
        .runtime
        .read_children(
            body.session_id,
            body.parent,
            body.cursor.map(inbound::child_cursor),
            body.byte_limit,
        )
        .await
        .map_err(failed(conn, Kind::READ_CHILDREN))?;
    let mut wire = outbound::children_page(&page);
    while wire.rows.len() > 1 && !fits(conn, ServerBody::ChildrenPage(wire.clone())) {
        shorten_children(&mut wire, body);
    }
    Ok(ServerBody::ChildrenPage(wire))
}

/// Drops the last row; the cursor then resumes at it.
fn shorten_children(page: &mut ChildrenPage, body: &ReadChildren) {
    if let Some(ToolOriginW::Script { ordinal, .. }) = page.rows.pop().map(|row| row.origin) {
        page.next = Some(ChildCursorW {
            session_id: body.session_id,
            parent: body.parent,
            high_water: page.total,
            next_ordinal: ordinal,
        });
    }
}

pub(super) async fn scripts(conn: &Conn, body: &ReadScripts) -> Result<ServerBody, WireError> {
    let cursor = body.cursor.map(inbound::script_cursor).transpose()?;
    let page = conn
        .shared
        .runtime
        .read_scripts(body.session_id, body.turn, cursor, body.byte_limit)
        .await
        .map_err(failed(conn, Kind::READ_SCRIPTS))?;
    // The first page fixed the bound at its head.
    let high_water = body
        .cursor
        .map_or(page.head.seq().get(), |cursor| cursor.high_water);
    let mut wire = outbound::scripts_page(&page);
    while wire.rows.len() > 1 && !fits(conn, ServerBody::ScriptsPage(wire.clone())) {
        shorten_scripts(&mut wire, body, high_water);
    }
    Ok(ServerBody::ScriptsPage(wire))
}

/// Drops the last row; the cursor then resumes after the one before it.
fn shorten_scripts(page: &mut ScriptsPage, body: &ReadScripts, high_water: u64) {
    page.rows.pop();
    page.next = Some(ScriptCursorW {
        session_id: body.session_id,
        turn: body.turn,
        high_water,
        after: page.rows.last().map(|row| row.requested_seq),
    });
}

/// The running script; rows that do not fit are only counted.
pub(super) async fn open(conn: &Conn, body: &ReadOpenScript) -> Result<ServerBody, WireError> {
    let read = conn
        .shared
        .runtime
        .read_open_script(body.session_id, body.byte_limit)
        .await
        .map_err(failed(conn, Kind::READ_OPEN_SCRIPT))?;
    let mut page = outbound::open_script(read.as_ref());
    while !fits(conn, ServerBody::OpenScriptPage(page.clone())) {
        let rows = page.open.as_deref_mut().map(|open| &mut open.rows);
        if rows.and_then(Vec::pop).is_none() {
            break;
        }
    }
    Ok(ServerBody::OpenScriptPage(page))
}

pub(super) async fn tool_args(conn: &Conn, body: &ReadToolArgs) -> Result<ServerBody, WireError> {
    let len = usize::try_from(body.len).unwrap_or(usize::MAX);
    if len > super::blob::max_chunk(conn) {
        return Err(malformed_request("range"));
    }
    let (runtime, session) = (&conn.shared.runtime, body.session_id);
    let read = match body.of {
        ToolArgsOf::Approval(id) => {
            runtime
                .read_approval_args(session, id, body.offset, body.len)
                .await
        }
        ToolArgsOf::Call(id) => {
            runtime
                .read_call_args(session, id, body.offset, body.len)
                .await
        }
    }
    .map_err(failed(conn, Kind::READ_TOOL_ARGS))?;
    Ok(ServerBody::ToolArgs(outbound::tool_args(body.of, read)))
}
