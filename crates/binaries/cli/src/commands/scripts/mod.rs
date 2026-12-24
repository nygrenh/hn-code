//! `hn-code scripts` and `hn-code calls`: what a turn's scripts were and what they called.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::{SessionId, ToolCallId, TurnId};
use client_state::view::{
    BlobTextStep, ChildCursor, Intent, IntentReply, MAX_SCRIPT_PAGE_BYTES, Q, ReadRequest,
    ScriptCursor, ScriptPageView, ScriptRowView, ToolArgsOf, ToolArgsText,
};
use serde_json::{Value, json};

use super::{connect, unexpected};
use crate::args::{CallsArgs, ScriptsArgs};
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// Lists the scripts of a turn, one page per call.
///
/// # Errors
///
/// Connection and request failures; with `--full` also a source that cannot be read.
pub(crate) async fn scripts(
    settings: &Settings,
    wanted: Option<&str>,
    args: ScriptsArgs,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let listed = scripts_on(&mut client, master, &args).await;
    client.shutdown().await;
    let (rows, next) = listed?;
    if json {
        let rows: Vec<_> = rows
            .iter()
            .map(|(row, source)| {
                let mut value = row_json(row);
                if let Some(value) = value.as_object_mut() {
                    value.insert("source".into(), json!(source));
                }
                value
            })
            .collect();
        output::json_line(&json!({ "scripts": rows, "next": next }))?;
        return Ok(Exit::Success);
    }
    if rows.is_empty() {
        output::line("no scripts")?;
    }
    for (row, source) in &rows {
        output::line(&script_text(row, source.is_some()))?;
        if let (true, Some(source)) = (args.full, source) {
            output::line(source)?;
        }
    }
    if let Some(next) = next {
        output::note(&format!("more scripts; continue with --after {next}"))?;
    }
    Ok(Exit::Success)
}

/// Scripts, each with its source as far as it is known, and where the next page starts.
type Scripts = (Vec<(ScriptRowView, Option<String>)>, Option<u64>);

async fn scripts_on(
    client: &mut Client,
    master: MasterId,
    args: &ScriptsArgs,
) -> Result<Scripts, Error> {
    let session = Q::new(master, args.session);
    let turn = match args.turn {
        Some(turn) => turn,
        None => match latest_turn(client, session).await? {
            Some(turn) => turn,
            None => return Ok((Vec::new(), None)),
        },
    };
    let cursor = match args.after {
        // A continued listing covers the same scripts and any that follow them.
        Some(after) => {
            let probe = script_page(client, session, turn, None).await?;
            if after >= probe.head_seq {
                return Ok((Vec::new(), None));
            }
            Some(ScriptCursor {
                high_water: probe.head_seq,
                after: Some(after),
            })
        }
        None => None,
    };
    let page = script_page(client, session, turn, cursor).await?;
    let next = page.next.and_then(|next| next.after);
    let mut rows = Vec::with_capacity(page.rows.len());
    for row in page.rows {
        let source = if row.args_complete() {
            client_present::source_in(&row.args_preview)
        } else if args.full {
            Some(complete_source(client, session, &row).await?)
        } else {
            None
        };
        rows.push((row, source));
    }
    Ok((rows, next))
}

async fn latest_turn(client: &mut Client, session: Q<SessionId>) -> Result<Option<TurnId>, Error> {
    let read = Intent::Read(ReadRequest::GetSession(session));
    let IntentReply::SessionDetail(detail) = client.request(read).await? else {
        return Err(unexpected());
    };
    Ok(detail.active_leaf)
}

async fn script_page(
    client: &mut Client,
    session: Q<SessionId>,
    turn: TurnId,
    cursor: Option<ScriptCursor>,
) -> Result<ScriptPageView<ScriptCursor>, Error> {
    let read = Intent::Read(ReadRequest::ReadScripts {
        session,
        turn,
        cursor,
        byte_limit: MAX_SCRIPT_PAGE_BYTES,
    });
    match client.request(read).await? {
        IntentReply::Scripts(page) => Ok(page),
        _ => Err(unexpected()),
    }
}

/// Reads the committed arguments of one script, checked against their digest.
async fn complete_source(
    client: &mut Client,
    session: Q<SessionId>,
    row: &ScriptRowView,
) -> Result<String, Error> {
    let invalid = |error| cli_err!(Runtime, "the script could not be read", error);
    let missing = || cli_err!(Runtime, "the script holds no source");
    let chunk = super::blob_chunk(client, session.master())?;
    let of = ToolArgsOf::Call(row.call_id);
    let mut reader =
        ToolArgsText::new(session, of, row.args_digest, row.args_size, chunk).map_err(invalid)?;
    let mut step = reader.start().map_err(invalid)?;
    loop {
        let read = match step {
            BlobTextStep::Done(text) => {
                return client_present::source_in(&text).ok_or_else(missing);
            }
            BlobTextStep::Read(read) => read,
        };
        let IntentReply::ToolArgs(range) = client.request(Intent::Read(read)).await? else {
            return Err(unexpected());
        };
        step = reader.push(range).map_err(invalid)?;
    }
}

/// Lists the calls a script made, one page per call.
///
/// # Errors
///
/// Connection and request failures.
pub(crate) async fn calls(
    settings: &Settings,
    wanted: Option<&str>,
    args: CallsArgs,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let session = Q::new(master, args.session);
    let page = calls_on(&mut client, session, args.script, args.from).await;
    client.shutdown().await;
    let page = page?;
    let next = page.next.map(|next| next.next_ordinal.saturating_add(1));
    if json {
        let rows: Vec<_> = page.rows.iter().map(row_json).collect();
        output::json_line(&json!({ "calls": rows, "total": page.total, "next": next }))?;
        return Ok(Exit::Success);
    }
    if page.rows.is_empty() {
        output::line("no calls")?;
    }
    for row in &page.rows {
        output::line(&call_text(row))?;
    }
    if let Some(next) = next {
        output::note(&format!(
            "{} in total; continue with --from {next}",
            client_present::call_count(page.total)
        ))?;
    }
    Ok(Exit::Success)
}

/// One page of calls from the 1-based call `from`.
async fn calls_on(
    client: &mut Client,
    session: Q<SessionId>,
    script: ToolCallId,
    from: u32,
) -> Result<ScriptPageView<ChildCursor>, Error> {
    let first = from.saturating_sub(1);
    if first == 0 {
        return call_page(client, session, script, None).await;
    }
    let mut probe = call_page(client, session, script, None).await?;
    if first >= probe.total {
        probe.rows.clear();
        probe.next = None;
        return Ok(probe);
    }
    let cursor = ChildCursor {
        high_water: probe.total,
        next_ordinal: first,
    };
    call_page(client, session, script, Some(cursor)).await
}

async fn call_page(
    client: &mut Client,
    session: Q<SessionId>,
    parent: ToolCallId,
    cursor: Option<ChildCursor>,
) -> Result<ScriptPageView<ChildCursor>, Error> {
    let read = Intent::Read(ReadRequest::ReadChildren {
        session,
        parent,
        cursor,
        byte_limit: MAX_SCRIPT_PAGE_BYTES,
    });
    match client.request(read).await? {
        IntentReply::Children(page) => Ok(page),
        _ => Err(unexpected()),
    }
}

/// `done`, `failed`, `running` or `waiting`.
fn state_text(row: &ScriptRowView) -> String {
    match row.status {
        Some(status) => {
            let mut text =
                client_present::tool_status(status).headline(client_present::Case::Lower);
            if let Some(code) = row.exit_code {
                text.push_str(&format!(" (exit {code})"));
            }
            text
        }
        None if row.started => "running".into(),
        None => "waiting".into(),
    }
}

fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

fn script_text(row: &ScriptRowView, known: bool) -> String {
    let title = client_state::view::subject_text(&row.subject)
        .unwrap_or_else(|| client_present::title_in(&row.args_preview));
    let mut text = format!("{}  {}  {}", row.call_id, state_text(row), one_line(&title));
    if let Some(digest) = &row.child_digest {
        text.push_str(&format!("  ({}", client_present::call_count(digest.total)));
        if let Some(files) = client_present::file_counts(digest) {
            text.push_str(&format!(", {}", files.to_lowercase()));
        }
        text.push(')');
    }
    if !known {
        text.push_str(&format!("  ({}; --full prints it all)", bytes(row)));
    }
    text.trim_end().to_owned()
}

fn bytes(row: &ScriptRowView) -> String {
    format!("{} long", client_present::bytes(row.args_size))
}

fn call_text(row: &ScriptRowView) -> String {
    let mut text = format!(
        "{:>4}  {}  {}  {}: {}",
        row.ordinal().saturating_add(1),
        row.call_id,
        state_text(row),
        row.tool,
        one_line(&client_present::row_line(row)),
    );
    if let Some(took) = row.duration_ms {
        text.push_str(&format!("  ({})", client_present::duration(took)));
    }
    text
}

/// One script or call as listed.
fn row_json(row: &ScriptRowView) -> Value {
    json!({
        "tool_call": row.call_id.to_string(),
        "turn": row.turn_id.to_string(),
        "script": row.origin.parent().map(|parent| parent.to_string()),
        "ordinal": row.ordinal(),
        "tool": row.tool,
        "subject": client_state::view::subject_text(&row.subject),
        "args_preview": row.args_preview,
        "args_complete": row.args_complete(),
        "args_size": row.args_size,
        "started": row.started,
        "status": row.status.map(client_state::view::ToolStatus::wire_name),
        "exit_code": row.exit_code,
        "duration_ms": row.duration_ms,
        "effects": row.partial_effects.wire_name(),
        "summary": row.summary,
        "calls": row.child_digest.as_ref().map(|digest| digest.total),
        "files": row.child_digest.as_ref().map(output::files),
        "requested_seq": row.requested_seq,
    })
}
