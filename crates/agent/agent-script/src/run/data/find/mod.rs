//! Finds the one call an id or its start names, and words how calls ended.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{
    BranchReads, CallIdPrefix, CallQuery, CallRow, CallState, OutputHandle, SubCallStatus,
};
use frame_protocol::{RaisedKind, SafeError};

use super::{raise, refused};
use crate::run::failures::bounded;

/// Most calls an ambiguous id names.
const MAX_CANDIDATES: usize = 5;

/// Finds the call whose id starts with `id`.
pub(super) async fn find(reads: &dyn BranchReads, id: &str) -> Result<CallRow, SafeError> {
    let prefix = CallIdPrefix::parse(id).map_err(|_error| {
        let shown = bounded(id);
        raise(
            RaisedKind::Value,
            format!("`{shown}` is not a call id or the start of one; recent_calls() lists them"),
        )
    })?;
    let query = CallQuery {
        id: Some(prefix),
        limit: u32::try_from(MAX_CANDIDATES + 1).unwrap_or(u32::MAX),
        ..CallQuery::default()
    };
    let mut found = reads
        .find_calls(query)
        .await
        .map_err(|error| refused(&error))?;
    if found.len() > 1 {
        return Err(raise(RaisedKind::Value, ambiguous(id, &found)));
    }
    if let Some(row) = found.pop() {
        return Ok(row);
    }
    // The store knows why a whole id is not on this branch.
    if let Some(call) = prefix.whole()
        && let Err(error) = reads.read_result(OutputHandle::grant(call)).await
    {
        return Err(refused(&error));
    }
    Err(raise(
        RaisedKind::Value,
        format!("no call of this conversation has an id that starts with {id}"),
    ))
}

fn ambiguous(id: &str, found: &[CallRow]) -> String {
    let named = found
        .iter()
        .take(MAX_CANDIDATES)
        .map(|row| {
            let subject = bounded(&row.subject);
            format!("{} ({} {subject})", row.call_id, row.tool)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let more = if found.len() > MAX_CANDIDATES {
        ", and more"
    } else {
        ""
    };
    format!("several calls start with {id}: {named}{more}; use a whole id")
}

pub(super) const fn status(state: CallState) -> &'static str {
    match state {
        CallState::Requested => "requested",
        CallState::AwaitingApproval => "awaiting approval",
        CallState::Running => "running",
        CallState::Ended(status) => match status {
            SubCallStatus::Ok => "ok",
            SubCallStatus::Error => "error",
            SubCallStatus::NotPermitted => "not permitted",
            SubCallStatus::Denied => "denied",
            SubCallStatus::ApprovalTimedOut => "approval timed out",
            SubCallStatus::TimedOut => "timed out",
            SubCallStatus::Cancelled => "cancelled",
            SubCallStatus::Interrupted => "interrupted",
            SubCallStatus::WorkspaceBusy => "workspace busy",
            SubCallStatus::ResourceBusy => "resource busy",
            SubCallStatus::EnvironmentChanged => "environment changed",
        },
    }
}
