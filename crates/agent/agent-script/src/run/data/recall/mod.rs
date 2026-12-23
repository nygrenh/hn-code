//! `recall`: gives an earlier call's result again without running the call.
use crate::prelude::*;

use std::time::Duration;

use agent::{
    CallIdPrefix, CallRow, CallState, KeptResult, OutputHandle, RUN_SCRIPT_NAME, ScriptContext,
    SubCallStatus,
};
use frame_protocol::RaisedKind;

use super::{Answer, find, map, output, raise, refused};
use crate::value::{self, Body};

/// Most recalled results the script's summary warns about.
const MAX_NAMED: usize = 3;

/// The results a script recalled that may be out of date.
#[derive(Debug, Default)]
pub(crate) struct Recalls {
    seen: Vec<agent::re_exports::ToolCallId>,
    lines: Vec<String>,
    more: usize,
}

impl Recalls {
    /// Records one recall; a call counts once, and only when its result may be stale.
    fn add(&mut self, row: &CallRow) {
        if row.this_turn && row.changes_since == 0 || self.seen.contains(&row.call_id) {
            return;
        }
        self.seen.push(row.call_id);
        if self.lines.len() == MAX_NAMED {
            self.more += 1;
            return;
        }
        let id = CallIdPrefix::short(row.call_id);
        let age = age(row.age.unwrap_or_default());
        let since = match row.changes_since {
            0 => "from an earlier turn, files may have changed since".to_owned(),
            1 => "1 edit or command ran since".to_owned(),
            count => format!("{count} edits or commands ran since"),
        };
        self.lines
            .push(format!("[recalled {id}: {age} old; {since}]"));
    }

    /// Returns the warnings, bounded in number and size.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines = self.lines.clone();
        if self.more > 0 {
            lines.push(format!(
                "[{} more recalled results may be stale]",
                self.more
            ));
        }
        lines
    }
}

fn age(age: Duration) -> String {
    match age.as_secs() {
        seconds @ 0..60 => format!("{seconds} s"),
        seconds @ 60..3600 => format!("{} min", seconds / 60),
        seconds @ 3600..86_400 => format!("{} h", seconds / 3600),
        seconds => format!("{} days", seconds / 86_400),
    }
}

pub(super) async fn recall(context: &ScriptContext<'_>, id: &str, recalls: &mut Recalls) -> Answer {
    let row = find::find(context.reads(), id).await?;
    let CallState::Ended(status) = row.state else {
        let state = find::status(row.state);
        return Err(raise(
            RaisedKind::Value,
            format!("call {id} has not ended: it is {state}"),
        ));
    };
    let handle = OutputHandle::grant(row.call_id);
    let kept = context
        .reads()
        .read_result(handle)
        .await
        .map_err(|error| refused(&error))?;
    let answer = if row.tool == RUN_SCRIPT_NAME {
        script(context, handle, &kept).await
    } else {
        native(context, &row, status, handle, &kept).await
    }?;
    recalls.add(&row);
    Ok(answer)
}

/// The printed text of a script, however it ended.
async fn script(context: &ScriptContext<'_>, handle: OutputHandle, kept: &KeptResult) -> Answer {
    let capture = kept.capture.ok_or_else(|| {
        raise(
            RaisedKind::Runtime,
            format!("the script printed nothing: {}", kept.summary),
        )
    })?;
    let body = output::load(context.reads(), handle)
        .await
        .map_err(|error| refused(&error))?;
    let cut = body.cut.then_some(value::TEXT_LIMIT);
    let reason = output::missing(capture.state).or(cut);
    Ok(map([
        ("call_id", Value::String(handle.call_id().to_string())),
        ("truncated", Value::Bool(reason.is_some())),
        ("reason", output::reason(reason, body.lossy)),
        ("text", Value::String(body.text)),
    ]))
}

/// The dict a tool call returned, or the error it raised.
async fn native(
    context: &ScriptContext<'_>,
    row: &CallRow,
    status: SubCallStatus,
    handle: OutputHandle,
    kept: &KeptResult,
) -> Answer {
    let name = &row.tool;
    let fail = |text: String| Err(raise(RaisedKind::Runtime, text));
    if !row.started {
        let status = find::status(row.state);
        return fail(format!("{name} never ran ({status}): {}", kept.summary));
    }
    let early = match status {
        SubCallStatus::Ok => None,
        SubCallStatus::TimedOut => Some("timed_out"),
        SubCallStatus::Error if kept.result.is_some() => None,
        SubCallStatus::Error => return fail(format!("{name} failed: {}", kept.summary)),
        _ => Some("interrupted"),
    };
    if early.is_some()
        && kept.result.is_none()
        && kept.capture.is_none_or(|kept| kept.captured_bytes == 0)
    {
        let status = find::status(row.state);
        let effects = if row.partial_effects {
            "; it may have changed something"
        } else {
            ""
        };
        return fail(format!("{name} was {status} and returned nothing{effects}"));
    }
    let Some(tool) = context.callables().known(name) else {
        return fail(format!(
            "the tool {name} no longer exists; read the text of this call with read_output"
        ));
    };
    let mut body = if value::has_text(tool) && kept.capture.is_some() {
        output::load(context.reads(), handle)
            .await
            .map_err(|error| refused(&error))?
    } else {
        Body::default()
    };
    body.cut |= early.is_some();
    let mut value = value::build(tool, handle.call_id(), kept.result.as_ref(), body)
        .map_err(|error| raise(RaisedKind::Runtime, error.to_string()))?;
    // A call that was cut short may still have left a result that looks complete.
    if let (Some(reason), Value::Map(fields)) = (early, &mut value)
        && let Some((_, told)) = fields.iter_mut().find(|(name, _)| name == "reason")
    {
        *told = Value::String(reason.to_owned());
    }
    Ok(value)
}
