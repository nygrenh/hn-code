//! Pages of script and child rows as a script sees them, and their cursors.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{CallPage, CallRow, CallState, CaptureState, OutputCapture, OutputHandle, PageCursor};
use event_records::{EventSeq, ToolCapture, ToolSubject};
use session::{
    ChildCursor, ErrorKind, ScriptCursor, ToolCallRecord, ToolCallState,
    re_exports::{Effects, SessionId, ToolCallId, TurnId},
};
use tokio::time::timeout;

use super::{
    super::{Resources, rejected},
    timed_out, unreadable,
};

const CALLS: &str = "calls";
const SCRIPTS: &str = "scripts";

impl Resources {
    pub(super) async fn calls_page(
        &self,
        parent: OutputHandle,
        cursor: Option<&PageCursor>,
        byte_limit: u32,
    ) -> Result<CallPage, agent::Error> {
        let parent = parent.call_id();
        let cursor = cursor
            .map(|cursor| child_cursor(cursor, parent))
            .transpose()?;
        let row = timeout(self.deadline, self.db.tool_call(parent))
            .await
            .map_err(|_elapsed| timed_out())?
            .map_err(unreadable)?
            .ok_or_else(rejected)?;
        if !self.may_read_turn(row.turn_id).await? {
            return Err(rejected());
        }
        let read = self.db.read_children(parent, cursor, byte_limit);
        let page = timeout(self.deadline, read)
            .await
            .map_err(|_elapsed| timed_out())?
            .map_err(page_refused)?;
        let next = page.next.map(|next| {
            cursor_text(
                CALLS,
                next.session_id,
                next.parent,
                u64::from(next.high_water),
                u64::from(next.next_ordinal),
            )
        });
        Ok(CallPage {
            rows: page.rows.iter().map(call_row).collect(),
            total: page.total,
            high_water: u64::from(page.total),
            next: next.transpose()?,
        })
    }

    pub(super) async fn scripts_page(
        &self,
        turn: TurnId,
        cursor: Option<&PageCursor>,
        byte_limit: u32,
    ) -> Result<CallPage, agent::Error> {
        let cursor = cursor
            .map(|cursor| script_cursor(cursor, turn))
            .transpose()?;
        if !self.may_read_turn(turn).await? {
            return Err(rejected());
        }
        let read = self.db.read_scripts(turn, cursor, byte_limit);
        let page = timeout(self.deadline, read)
            .await
            .map_err(|_elapsed| timed_out())?
            .map_err(page_refused)?;
        let high_water = cursor.map_or(page.head.seq(), |cursor| cursor.high_water);
        let next = page.next.map(|next| {
            cursor_text(
                SCRIPTS,
                next.session_id,
                next.turn,
                next.high_water.get(),
                next.after.map_or(0, EventSeq::get),
            )
        });
        Ok(CallPage {
            rows: page.rows.iter().map(call_row).collect(),
            total: page.total,
            high_water: high_water.get(),
            next: next.transpose()?,
        })
    }
}

/// `kind:session:owner:high_water:position`; the store checks it against its rows.
fn cursor_text(
    kind: &str,
    session: SessionId,
    owner: impl std::fmt::Display,
    high_water: u64,
    position: u64,
) -> Result<PageCursor, agent::Error> {
    PageCursor::try_new(format!("{kind}:{session}:{owner}:{high_water}:{position}"))
}

fn child_cursor(cursor: &PageCursor, parent: ToolCallId) -> Result<ChildCursor, agent::Error> {
    let (session_id, owner, high_water, position) = parse(cursor, CALLS)?;
    if owner.parse::<ToolCallId>().ok() != Some(parent) {
        return Err(foreign());
    }
    Ok(ChildCursor {
        session_id,
        parent,
        high_water: u32::try_from(high_water).map_err(|_large| foreign())?,
        next_ordinal: u32::try_from(position).map_err(|_large| foreign())?,
    })
}

fn script_cursor(cursor: &PageCursor, turn: TurnId) -> Result<ScriptCursor, agent::Error> {
    let (session_id, owner, high_water, position) = parse(cursor, SCRIPTS)?;
    if owner.parse::<TurnId>().ok() != Some(turn) {
        return Err(foreign());
    }
    Ok(ScriptCursor {
        session_id,
        turn,
        high_water: EventSeq::new(high_water).map_err(|_invalid| foreign())?,
        after: Some(EventSeq::new(position).map_err(|_invalid| foreign())?),
    })
}

fn parse<'a>(
    cursor: &'a PageCursor,
    kind: &str,
) -> Result<(SessionId, &'a str, u64, u64), agent::Error> {
    let mut parts = cursor.as_str().split(':');
    let mut part = || parts.next().ok_or_else(foreign);
    if part()? != kind {
        return Err(foreign());
    }
    let session = part()?.parse().map_err(|_invalid| foreign())?;
    let owner = part()?;
    let high_water = part()?.parse().map_err(|_invalid| foreign())?;
    let position = part()?.parse().map_err(|_invalid| foreign())?;
    if parts.next().is_some() {
        return Err(foreign());
    }
    Ok((session, owner, high_water, position))
}

fn foreign() -> agent::Error {
    agent::Error::new(
        agent::ErrorKind::InvalidRequest,
        "the cursor does not belong to this listing; start again without one",
    )
}

fn page_refused(error: session::Error) -> agent::Error {
    match error.kind() {
        ErrorKind::NotFound { .. } => rejected(),
        ErrorKind::InvalidValue {
            field: "byte_limit",
        } => agent::Error::new(
            agent::ErrorKind::InvalidRequest,
            "limit is smaller than the next row; use a larger one",
        ),
        ErrorKind::InvalidValue { field: "cursor" } => foreign(),
        _ => unreadable(error),
    }
}

/// What is stored of a call's output; `None` when it recorded none.
pub(super) fn capture(row: &ToolCallRecord) -> Option<OutputCapture> {
    let Some(ToolCapture {
        state,
        retained_start,
        retained_bytes,
        total_bytes,
        ..
    }) = row.capture
    else {
        let size = row.output.as_ref()?.size;
        let mut capture = OutputCapture::complete(size);
        if row.output_truncated {
            capture.state = CaptureState::Capped;
            capture.original_bytes = None;
        }
        return Some(capture);
    };
    Some(OutputCapture {
        state: match state {
            event_records::CaptureState::Complete => CaptureState::Complete,
            event_records::CaptureState::Capped => CaptureState::Capped,
            event_records::CaptureState::Incomplete => CaptureState::Incomplete,
            event_records::CaptureState::Missing => CaptureState::Missing,
        },
        retained_start,
        captured_bytes: retained_bytes,
        original_bytes: total_bytes,
    })
}

fn call_row(row: &ToolCallRecord) -> CallRow {
    let state = match (row.state, row.status) {
        (ToolCallState::Requested, _) => CallState::Requested,
        (ToolCallState::AwaitingApproval, _) => CallState::AwaitingApproval,
        (ToolCallState::Running, _) | (ToolCallState::Completed, None) => CallState::Running,
        (ToolCallState::Completed, Some(status)) => {
            CallState::Ended(turn_engine::sub_call_status(status))
        }
    };
    CallRow {
        call_id: row.tool_call_id,
        turn_id: row.turn_id,
        ordinal: row.origin.ordinal(),
        tool: row.tool_name.as_str().to_owned(),
        subject: subject(&row.subject),
        state,
        started: row.started_seq.is_some(),
        exit_code: row.exit_code,
        summary: row
            .summary
            .as_ref()
            .map_or_else(String::new, |text| text.as_str().to_owned()),
        duration_ms: row.duration_ms,
        partial_effects: row.partial_effects == Effects::Possible,
        capture: capture(row),
        children: row.child_digest.as_ref().map(|digest| digest.total),
    }
}

fn subject(subject: &ToolSubject) -> String {
    match subject {
        ToolSubject::Refusal | ToolSubject::Delegated => String::new(),
        ToolSubject::Paths { paths, omitted } => {
            let shown = join(paths.iter().map(|path| path.as_str()), ", ");
            with_omitted(shown, u64::from(*omitted), "paths")
        }
        ToolSubject::Argv { words, omitted } => {
            let shown = join(words.iter().map(|word| word.as_str()), " ");
            with_omitted(shown, u64::from(*omitted), "words")
        }
        ToolSubject::OpaqueCommand {
            text,
            omitted_bytes,
        } => with_omitted(text.as_str().to_owned(), *omitted_bytes, "bytes"),
        ToolSubject::Other(text) => text.as_str().to_owned(),
    }
}

fn with_omitted(shown: String, omitted: u64, unit: &str) -> String {
    if omitted == 0 {
        shown
    } else {
        format!("{shown} … (+{omitted} more {unit})")
    }
}

fn join<'a>(parts: impl Iterator<Item = &'a str>, separator: &str) -> String {
    parts.collect::<Vec<_>>().join(separator)
}
