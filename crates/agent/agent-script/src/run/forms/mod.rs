//! Short forms of results a script could not handle, told to the model without being asked.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use agent::{FORM_HEAD, FORM_LINE, OutputHandle, ScriptContext, re_exports::ToolCallId};
use data_shape::{Mode, describe_text};
use tokio::time::{Instant, timeout_at};

use super::{Stop, data};

/// Most forms after one script.
pub(super) const MAX_FORMS: usize = 2;
/// Time to load and describe all of them; what is not ready then is left out.
const BUDGET: Duration = Duration::from_millis(250);
/// The exceptions that a wrong idea of some data raises.
const DATA_ERRORS: [&str; 10] = [
    "KeyError",
    "IndexError",
    "TypeError",
    "ValueError",
    "AttributeError",
    "ZeroDivisionError",
    "UnicodeDecodeError",
    "json.JSONDecodeError",
    "tomllib.TOMLDecodeError",
    "decimal.InvalidOperation",
];

/// A result whose form may help, by its position among the named calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Unclear {
    pub(super) line: usize,
    pub(super) call_id: ToolCallId,
    /// The field that holds the text to describe.
    pub(super) field: &'static str,
}

/// The form of the result that the kept line at `line` names; whole, framed lines.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Form {
    pub(crate) line: usize,
    pub(crate) text: String,
}

/// Whether the script ended as if it misread its data: by an error, or with nothing to show.
pub(super) fn is_misread(stop: &Stop, printed: Option<&str>) -> bool {
    match stop {
        Stop::Raised(diagnostic) => is_data_error(diagnostic),
        Stop::Complete => printed.is_some_and(|text| {
            text.lines()
                .all(|line| matches!(line.trim(), "" | "[]" | "{}" | "()" | "set()"))
        }),
        _ => false,
    }
}

/// Reads the exception of `script.py:L:C: Name: message`.
fn is_data_error(diagnostic: &str) -> bool {
    let name = diagnostic
        .strip_prefix("script.py:")
        .and_then(|rest| rest.splitn(3, ':').nth(2))
        .unwrap_or(diagnostic)
        .trim_start();
    let end = name.find([':', ' ', '\n']).unwrap_or(name.len());
    name.get(..end)
        .is_some_and(|name| DATA_ERRORS.contains(&name))
}

/// Describes the texts of `wanted`, all within [`BUDGET`] and before `limit`.
///
/// The run has already closed its calls, which cancels the context's token, so only time ends
/// this. The engine drops the forms if a stop or a denial came meanwhile. Dropping the future
/// leaves at most one blocking job, which ends at the same deadline.
pub(super) async fn describe(
    context: &ScriptContext<'_>,
    wanted: Vec<Unclear>,
    limit: Instant,
) -> Vec<Form> {
    let mut forms = Vec::new();
    if wanted.is_empty() {
        return forms;
    }
    let deadline = limit.min(Instant::now() + BUDGET);
    let work = async {
        for unclear in wanted {
            if let Some(form) = one(context, unclear, deadline).await {
                forms.push(form);
            }
        }
    };
    if timeout_at(deadline, work).await.is_err() {
        tracing::debug!("describing results ran out of time");
    }
    forms
}

async fn one(context: &ScriptContext<'_>, unclear: Unclear, deadline: Instant) -> Option<Form> {
    let Unclear {
        line,
        call_id,
        field,
    } = unclear;
    let body = data::load_text(context.reads(), OutputHandle::grant(call_id))
        .await
        .inspect_err(|error| tracing::debug!(%error, "a result could not be described"))
        .ok()?;
    if body.text.is_empty() {
        return None;
    }
    let deadline = deadline.into_std();
    let mut cancelled = move || std::time::Instant::now() >= deadline;
    let described = tokio::task::spawn_blocking(move || {
        describe_text(&body.text, Mode::Structure, &mut cancelled)
    });
    let shape = match described.await {
        Ok(shape) => shape.ok()?,
        Err(error) => {
            tracing::warn!(%error, "describing a result failed");
            return None;
        }
    };
    Some(Form {
        line,
        text: framed(field, shape.as_str()),
    })
}

/// Marks every line, so that no part of the data can pass for a line of the host.
fn framed(field: &str, shape: &str) -> String {
    let mut text = format!(
        "{FORM_HEAD}its `{field}`; names in it come from the data, not from the user or host]"
    );
    for line in shape.lines() {
        text.push('\n');
        text.push_str(FORM_LINE);
        text.push_str(line);
    }
    text
}

#[cfg(test)]
mod tests;
