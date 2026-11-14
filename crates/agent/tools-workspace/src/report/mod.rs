//! Turning tool results into outcomes the model reads.
use crate::prelude::*;

use agent::{MAX_TOOL_SUMMARY_BYTES, ToolContext, ToolOutcome, ToolStatus};

use crate::bounded::{Step, bounded};

/// Media type of text output blobs.
pub(crate) const TEXT_MEDIA_TYPE: &str = "text/plain";

/// Ends a call: model-actionable errors become error outcomes, the rest fail the call.
pub(crate) fn finish(result: Result<ToolOutcome, Error>) -> Result<ToolOutcome, agent::Error> {
    match result {
        Ok(outcome) => Ok(outcome),
        Err(error) if model_facing(&error.kind()) => Ok(failed(error.message())),
        Err(error) => {
            let kind = match error.kind() {
                ErrorKind::Blobs => agent::ErrorKind::Blobs,
                ErrorKind::Command => agent::ErrorKind::Process,
                _ => agent::ErrorKind::Internal,
            };
            let message = error.message().to_owned();
            Err(error_base::translate(error, kind, message))
        }
    }
}

/// Whether the model can act on an error of `kind`.
pub(crate) const fn model_facing(kind: &ErrorKind) -> bool {
    !matches!(
        kind,
        ErrorKind::Blobs | ErrorKind::Command | ErrorKind::Internal
    )
}

/// An error outcome with `message` as its text.
pub(crate) fn failed(message: &str) -> ToolOutcome {
    ToolOutcome::new(
        ToolStatus::Error {
            message: message.to_owned(),
        },
        message,
    )
}

/// A bounded wait that ended before its work did.
pub(crate) enum Stopped {
    TimedOut(&'static str),
    Cancelled(&'static str),
}

impl From<Stopped> for ToolOutcome {
    fn from(stopped: Stopped) -> Self {
        match stopped {
            Stopped::TimedOut(tool) => Self::new(ToolStatus::TimedOut, format!("{tool} timed out")),
            Stopped::Cancelled(tool) => {
                Self::new(ToolStatus::Cancelled, format!("{tool} was cancelled"))
            }
        }
    }
}

/// The value of a finished wait, or how `tool` was stopped.
pub(crate) fn unfinished<T>(step: Step<T>, tool: &'static str) -> Result<T, Stopped> {
    match step {
        Step::Done(value) => Ok(value),
        Step::TimedOut => Err(Stopped::TimedOut(tool)),
        Step::Cancelled => Err(Stopped::Cancelled(tool)),
    }
}

/// `header` and `body` as the summary; a body that does not fit is also stored as a blob.
pub(crate) async fn text(
    context: &ToolContext<'_>,
    tool: &'static str,
    header: &str,
    body: String,
) -> Result<ToolOutcome, Error> {
    if header.len() + 1 + body.len() <= MAX_TOOL_SUMMARY_BYTES {
        return Ok(ToolOutcome::new(
            ToolStatus::Ok,
            format!("{header}\n{body}"),
        ));
    }
    let put = context
        .blobs()
        .put(TEXT_MEDIA_TYPE, body.clone().into_bytes());
    let blob = match unfinished(bounded(context, put).await, tool) {
        Ok(stored) => stored.map_err(|error| {
            let message = error.message().to_owned();
            error_base::translate(error, ErrorKind::Blobs, message)
        })?,
        Err(stopped) => return Ok(stopped.into()),
    };
    let summary =
        format!("{header} [truncated: the start is shown, the full text is stored]\n{body}");
    Ok(ToolOutcome::new(ToolStatus::Ok, summary)
        .with_preview(body)
        .with_output(blob)
        .with_truncated_output())
}
