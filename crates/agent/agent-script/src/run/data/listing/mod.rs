//! Pages of recorded calls and scripts.
use crate::prelude::*;

use agent::{CallPage, CallRow, CallState, SubCallStatus};

use super::{integer, map};

/// Turns a page into the declared dict.
pub(super) fn page(page: CallPage) -> Value {
    let next = page
        .next
        .map_or(Value::None, |next| Value::String(next.as_str().to_owned()));
    map([
        (
            "rows",
            Value::List(page.rows.into_iter().map(row).collect()),
        ),
        ("total", integer(page.total.into())),
        ("high_water", integer(page.high_water)),
        ("next_cursor", next),
    ])
}

fn row(row: CallRow) -> Value {
    let captured = row.capture.map(|capture| capture.captured_bytes);
    let truncated = row.capture.is_some_and(|capture| capture.is_truncated());
    map([
        ("call_id", Value::String(row.call_id.to_string())),
        ("turn_id", Value::String(row.turn_id.to_string())),
        ("ordinal", integer(row.ordinal.into())),
        ("tool", Value::String(row.tool)),
        ("subject", Value::String(row.subject)),
        ("status", Value::String(status(row.state).to_owned())),
        ("started", Value::Bool(row.started)),
        (
            "exit_code",
            row.exit_code
                .map_or(Value::None, |code| Value::Integer(code.into())),
        ),
        ("summary", Value::String(row.summary)),
        ("duration_ms", row.duration_ms.map_or(Value::None, integer)),
        ("partial_effects", Value::Bool(row.partial_effects)),
        ("captured_bytes", captured.map_or(Value::None, integer)),
        ("truncated", Value::Bool(truncated)),
        (
            "calls",
            row.children
                .map_or(Value::None, |count| integer(count.into())),
        ),
    ])
}

const fn status(state: CallState) -> &'static str {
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
