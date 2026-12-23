//! What each call's end means for the script.
use crate::prelude::*;

use agent::{Effect, SubCallOutcome, SubCallStatus};
use frame_protocol::{CallResult, RaisedKind};

use super::{Stop, cuts::Cut, data::raise};
use crate::{
    effects::CallKind,
    value::{self, Body},
};

/// Memory one result costs beyond its body.
const RESULT_OVERHEAD: usize = 2048;

/// A result waiting for the script to block.
pub(super) struct Ready {
    pub(super) result: CallResult,
    pub(super) bytes: usize,
    /// Whether a child exists behind it.
    pub(super) child: bool,
    /// Set when the result is incomplete.
    pub(super) cut: Option<Cut>,
    pub(super) kind: CallKind,
}

/// Whether a call may start before the script awaits it: only a pure read may.
pub(super) fn kind(tool: &ToolDescriptor) -> CallKind {
    if tool.effects() == Effect::ReadWorkspace.into() {
        CallKind::Read
    } else {
        CallKind::Effect
    }
}

/// Maps a committed end to a value, a catchable exception or the script's end.
pub(super) fn settle(
    call_id: u64,
    tool: &ToolDescriptor,
    outcome: &SubCallOutcome,
    body: Result<Body, agent::Error>,
) -> Result<Ready, Stop> {
    let name = tool.name().as_str();
    let said = match outcome.diagnostic() {
        "" => "no details",
        text => text,
    };
    let bytes = body.as_ref().map_or(0, |body| body.text.len()) + RESULT_OVERHEAD;
    let body_cut = body.as_ref().is_ok_and(|body| body.cut);
    let result = match outcome.status() {
        SubCallStatus::Error if outcome.result().is_none() => {
            Err(raise(RaisedKind::Runtime, format!("{name} failed: {said}")))
        }
        SubCallStatus::Ok | SubCallStatus::Error => {
            let unusable = |error: String| {
                raise(
                    RaisedKind::Runtime,
                    format!("{name} ran, but its result cannot be loaded: {error}"),
                )
            };
            body.map_err(|error| unusable(error.message().to_owned()))
                .and_then(|body| {
                    value::result(tool, outcome, body).map_err(|error| unusable(error.to_string()))
                })
        }
        SubCallStatus::WorkspaceBusy
        | SubCallStatus::ResourceBusy
        | SubCallStatus::EnvironmentChanged => Err(raise(
            RaisedKind::Runtime,
            format!("{name} did not run: {said}"),
        )),
        SubCallStatus::NotPermitted => {
            return Err(Stop::Refused(format!(
                "PermissionError: {name} is not permitted: {said}"
            )));
        }
        SubCallStatus::Denied => {
            return Err(Stop::Refused(format!(
                "PermissionError: the user denied {name}: {said}"
            )));
        }
        SubCallStatus::ApprovalTimedOut => {
            return Err(Stop::Refused(format!(
                "PermissionError: nobody approved {name} in time"
            )));
        }
        SubCallStatus::TimedOut => {
            let page = outcome.output_ref().map_or_else(String::new, |handle| {
                format!(
                    "; read its partial output with print(read_output(\"{}\")[\"text\"])",
                    handle.call_id()
                )
            });
            return Err(Stop::ChildTimedOut(format!(
                "TimeoutError: {name} timed out: {said}{page}"
            )));
        }
        SubCallStatus::Cancelled | SubCallStatus::Interrupted => {
            return Err(Stop::Cancelled);
        }
    };
    // A result that could not be loaded raised instead.
    let cut = result
        .is_ok()
        .then(|| Cut::of(name, outcome, body_cut))
        .flatten();
    Ok(Ready {
        result: CallResult { call_id, result },
        bytes,
        child: true,
        cut,
        kind: kind(tool),
    })
}
