//! What each call's end means for the script.
use crate::prelude::*;

use agent::{CallIdPrefix, Effect, SubCallOutcome, SubCallStatus};
use frame_protocol::{CallResult, RaisedKind};

use super::{Stop, cuts::Cut, data::raise, failures::Failure, kept::Kept};
use crate::{
    effects::CallKind,
    value::{self, Body},
};

/// Memory one result costs beyond its text and structure.
const RESULT_OVERHEAD: usize = 2048;
/// Memory one value of a list costs the helper beyond its text.
const ITEM_OVERHEAD: usize = 32;

/// A result waiting for the script to block.
pub(super) struct Ready {
    pub(super) result: CallResult,
    pub(super) bytes: usize,
    /// Whether a child exists behind it.
    pub(super) child: bool,
    /// Set when the result is incomplete.
    pub(super) cut: Option<Cut>,
    /// Set when the call raises.
    pub(super) failure: Option<Failure>,
    pub(super) kind: CallKind,
    /// Set when its result can be recalled.
    pub(super) kept: Option<Kept>,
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
///
/// `subject` names what the call was about, for a failure.
pub(super) fn settle(
    call_id: u64,
    tool: &ToolDescriptor,
    subject: &str,
    outcome: &SubCallOutcome,
    body: Result<Body, agent::Error>,
) -> Result<Ready, Stop> {
    let name = tool.name().as_str();
    let said = match outcome.diagnostic() {
        "" => "no details",
        text => text,
    };
    let text_bytes = body.as_ref().map_or(0, |body| body.text.len());
    let structure_bytes = outcome
        .result()
        .map_or(0, agent::ScriptResult::structure_bytes);
    let cut = body
        .as_ref()
        .ok()
        .and_then(|body| Cut::of(name, outcome, body));
    let kept = Kept::of(
        tool,
        kind(tool),
        subject,
        outcome,
        body.as_ref().ok().map(|body| body.text.as_str()),
    );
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
                    value::build(tool, outcome.call_id(), outcome.result(), body)
                        .map_err(|error| unusable(error.to_string()))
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
            let page = if value::has_text(tool) {
                let id = CallIdPrefix::short(outcome.call_id());
                format!("; recall(\"{id}\") gives what it wrote before that")
            } else {
                String::new()
            };
            return Err(Stop::ChildTimedOut(format!(
                "TimeoutError: {name} timed out: {said}{page}"
            )));
        }
        SubCallStatus::Cancelled | SubCallStatus::Interrupted => {
            return Err(Stop::Cancelled);
        }
    };
    let items = result.as_ref().map_or(0, frame_protocol::Value::tokens);
    let failure = result
        .as_ref()
        .err()
        .map(|error| Failure::new(name, subject, &error.message));
    Ok(Ready {
        // A result that could not be loaded raised instead.
        cut: result.is_ok().then_some(cut).flatten(),
        result: CallResult { call_id, result },
        bytes: text_bytes + structure_bytes + items * ITEM_OVERHEAD + RESULT_OVERHEAD,
        child: true,
        failure,
        kind: kind(tool),
        kept,
    })
}
