//! Turning tool results into outcomes the model reads.
use crate::prelude::*;

use agent::{
    FieldValue, MAX_TOOL_SUMMARY_BYTES, ScriptResult, ToolContext, ToolOutcome, ToolStatus,
    Truncation,
};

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

/// Reports arguments that [`agent::Tool::prepare`] refused.
pub(crate) fn refused(error: Error) -> agent::Error {
    let kind = if model_facing(&error.kind()) {
        agent::ErrorKind::InvalidRequest
    } else {
        agent::ErrorKind::Internal
    };
    let message = error.message().to_owned();
    error_base::translate(error, kind, message)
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

/// Converts a typed-result construction failure into an internal error.
pub(crate) fn typed(result: Result<ScriptResult, agent::Error>) -> Result<ScriptResult, Error> {
    result.map_err(|error| tools_workspace_err!(Internal, "typed result is invalid", error))
}

/// The metadata fields of a typed result, in declaration order.
#[derive(Default)]
pub(crate) struct Meta(Vec<(&'static str, FieldValue)>);

impl Meta {
    pub(crate) fn flag(mut self, name: &'static str, value: bool) -> Self {
        self.0.push((name, FieldValue::Bool(value)));
        self
    }

    pub(crate) fn int(mut self, name: &'static str, value: u64) -> Self {
        self.0.push((
            name,
            FieldValue::Int(i64::try_from(value).unwrap_or(i64::MAX)),
        ));
        self
    }

    pub(crate) fn maybe_signed(mut self, name: &'static str, value: Option<i32>) -> Self {
        let value = value.map_or(FieldValue::Null, |value| FieldValue::Int(i64::from(value)));
        self.0.push((name, value));
        self
    }

    pub(crate) fn label(mut self, name: &'static str, value: &str) -> Self {
        self.0.push((name, FieldValue::Text(value.to_owned())));
        self
    }

    pub(crate) fn maybe_int(self, name: &'static str, value: Option<u64>) -> Self {
        match value {
            Some(value) => self.int(name, value),
            None => self.null(name),
        }
    }

    pub(crate) fn maybe_label(self, name: &'static str, value: Option<&str>) -> Self {
        match value {
            Some(value) => self.label(name, value),
            None => self.null(name),
        }
    }

    pub(crate) fn null(mut self, name: &'static str) -> Self {
        self.0.push((name, FieldValue::Null));
        self
    }

    /// Adds every field to `result`.
    pub(crate) fn apply(self, result: ScriptResult) -> Result<ScriptResult, Error> {
        self.0
            .into_iter()
            .try_fold(result, |result, (name, value)| {
                typed(result.with_field(name, value))
            })
    }
}

/// `header` and `body` as the summary; a body that does not fit is previewed and stored as a blob.
///
/// The script-facing result carries the body itself, inline or as the stored blob, and `meta`.
pub(crate) async fn text(
    context: &ToolContext<'_>,
    tool: &'static str,
    header: &str,
    body: String,
    truncation: Truncation,
    meta: Meta,
) -> Result<ToolOutcome, Error> {
    if header.len() + 1 + body.len() <= MAX_TOOL_SUMMARY_BYTES {
        let result = meta.apply(ScriptResult::new(truncation))?;
        let result = typed(result.with_text(body.as_str()))?;
        return Ok(
            ToolOutcome::new(ToolStatus::Ok, format!("{header}\n{body}")).with_result(result),
        );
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
    let summary = format!("{header} [the start is shown; the full text is stored]");
    let result = meta
        .apply(ScriptResult::new(truncation))?
        .with_blob(blob.clone());
    Ok(ToolOutcome::new(ToolStatus::Ok, summary)
        .with_preview(body)
        .with_output(blob)
        .with_truncated_output()
        .with_result(result))
}
