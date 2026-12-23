//! `recent_calls`: finds earlier calls when their ids are not known.
use crate::prelude::*;

use agent::{CallQuery, CallRow, RUN_SCRIPT_NAME, ScriptContext};
use frame_protocol::{RaisedKind, SafeError};

use super::{Answer, find, integer, map, options::Options, raise, refused};

const DEFAULT_ROWS: u64 = 20;
const MAX_ROWS: u64 = 100;

pub(super) async fn recent_calls(context: &ScriptContext<'_>, options: Option<Value>) -> Answer {
    let mut options = Options::new("recent_calls", options)?;
    let limit = options.number("limit", 1, MAX_ROWS)?;
    let tool = options.text("tool")?;
    let contains = options.text("contains")?;
    let script = options.text("script_id")?;
    options.finish()?;
    if let Some(name) = &tool {
        check_tool(context, name, contains.is_some())?;
    }
    let script = match script {
        None => None,
        Some(id) => {
            let row = find::find(context.reads(), &id).await?;
            if row.tool != RUN_SCRIPT_NAME {
                return Err(raise(
                    RaisedKind::Value,
                    format!("{id} is a call of {}, not a script", row.tool),
                ));
            }
            Some(row.call_id)
        }
    };
    let query = CallQuery {
        id: None,
        script,
        tool,
        contains,
        limit: u32::try_from(limit.unwrap_or(DEFAULT_ROWS)).unwrap_or(u32::MAX),
    };
    let rows = context
        .reads()
        .find_calls(query)
        .await
        .map_err(|error| refused(&error))?;
    Ok(Value::List(rows.into_iter().map(row).collect()))
}

/// Refuses a filter that could never match, which would look like "nothing ran".
fn check_tool(context: &ScriptContext<'_>, name: &str, contains: bool) -> Result<(), SafeError> {
    if name == RUN_SCRIPT_NAME {
        if contains {
            return Err(raise(
                RaisedKind::Value,
                "contains does not search scripts; leave it out",
            ));
        }
    } else if context.callables().known(name).is_none() {
        return Err(raise(
            RaisedKind::Value,
            format!("there is no tool `{name}`"),
        ));
    }
    Ok(())
}

/// Turns a row into the declared dict.
fn row(row: CallRow) -> Value {
    let id = |id: agent::re_exports::ToolCallId| Value::String(id.to_string());
    map([
        ("call_id", id(row.call_id)),
        ("script_id", row.script.map_or(Value::None, id)),
        ("tool", Value::String(row.tool)),
        ("subject", Value::String(row.subject)),
        ("status", Value::String(find::status(row.state).to_owned())),
        (
            "exit_code",
            row.exit_code
                .map_or(Value::None, |code| Value::Integer(code.into())),
        ),
        ("size", integer(row.kept_bytes)),
        (
            "age_s",
            row.age.map_or(Value::None, |age| integer(age.as_secs())),
        ),
        ("changes_since", integer(row.changes_since)),
    ])
}
