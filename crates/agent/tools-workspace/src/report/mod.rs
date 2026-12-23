//! Turning tool results into outcomes the model reads.
use crate::prelude::*;

use agent::{
    FieldValue, MAX_TOOL_SUMMARY_BYTES, Records, ScriptResult, ToolContext, ToolOutcome,
    ToolStatus, Truncation,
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

/// Reason of a result whose text had invalid UTF-8 replaced; nothing is missing.
pub(crate) const INVALID_UTF8: &str = "invalid_utf8";

/// The fields of a typed result, and what is missing from it.
#[derive(Default)]
pub(crate) struct Meta {
    fields: Vec<(&'static str, FieldValue)>,
    reason: Option<&'static str>,
    body_cut: bool,
    fields_cut: bool,
}

impl Meta {
    /// Says which limit left data out of the body, if any did.
    pub(crate) fn truncated(mut self, reason: Option<&'static str>) -> Self {
        self.body_cut |= reason.is_some();
        self.reason = self.reason.or(reason);
        self
    }

    /// Says which limit left data out of the fields, but not out of the body.
    pub(crate) fn cut_fields(mut self, reason: Option<&'static str>) -> Self {
        self.fields_cut |= reason.is_some();
        self.reason = self.reason.or(reason);
        self
    }

    /// Reports something that leaves no data out; a limit named earlier wins.
    pub(crate) fn noted(mut self, reason: Option<&'static str>) -> Self {
        self.reason = self.reason.or(reason);
        self
    }

    pub(crate) fn set(mut self, name: &'static str, value: FieldValue) -> Self {
        self.fields.push((name, value));
        self
    }

    pub(crate) fn flag(self, name: &'static str, value: bool) -> Self {
        self.set(name, FieldValue::Bool(value))
    }

    pub(crate) fn int(self, name: &'static str, value: u64) -> Self {
        self.set(name, int(value))
    }

    pub(crate) fn maybe_int(self, name: &'static str, value: Option<u64>) -> Self {
        self.set(name, value.map_or(FieldValue::Null, int))
    }

    pub(crate) fn maybe_signed(self, name: &'static str, value: Option<i32>) -> Self {
        let value = value.map_or(FieldValue::Null, |value| FieldValue::Int(i64::from(value)));
        self.set(name, value)
    }

    pub(crate) fn text(self, name: &'static str, value: &str) -> Self {
        self.set(name, FieldValue::Text(value.to_owned()))
    }

    pub(crate) fn maybe_text(self, name: &'static str, value: Option<&str>) -> Self {
        let value = value.map_or(FieldValue::Null, |value| FieldValue::Text(value.to_owned()));
        self.set(name, value)
    }

    pub(crate) fn records(self, name: &'static str, records: Records) -> Self {
        self.set(name, FieldValue::Records(records))
    }

    /// Builds the result; its body is still to be added.
    pub(crate) fn build(self) -> Result<ScriptResult, Error> {
        let mut result = ScriptResult::new(if self.body_cut {
            Truncation::Truncated
        } else {
            Truncation::Complete
        });
        if self.fields_cut {
            result = result.with_cut_fields();
        }
        if let Some(reason) = self.reason {
            result = typed(result.with_reason(reason))?;
        }
        self.fields
            .into_iter()
            .try_fold(result, |result, (name, value)| {
                typed(result.with_field(name, value))
            })
    }
}

/// An integer value; one that is too large saturates.
pub(crate) fn int(value: u64) -> FieldValue {
    FieldValue::Int(i64::try_from(value).unwrap_or(i64::MAX))
}

/// Appends a record that is known to fit.
pub(crate) fn push(records: &mut Records, row: Vec<FieldValue>) -> Result<(), Error> {
    records
        .push(row)
        .map_err(|error| tools_workspace_err!(Internal, "typed result is invalid", error))
}

/// `header` and `body` as the summary; a body that does not fit is previewed and stored as a blob.
///
/// The typed result carries the body itself, inline or as the stored blob, and `meta`.
pub(crate) async fn text(
    context: &ToolContext<'_>,
    tool: &'static str,
    header: &str,
    body: String,
    meta: Meta,
) -> Result<ToolOutcome, Error> {
    if header.len() + 1 + body.len() <= MAX_TOOL_SUMMARY_BYTES {
        let result = meta.build()?;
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
    let result = meta.build()?.with_blob(blob.clone());
    Ok(ToolOutcome::new(ToolStatus::Ok, summary)
        .with_preview(body)
        .with_output(blob)
        .with_truncated_output()
        .with_result(result))
}
