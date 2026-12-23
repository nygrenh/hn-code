//! Answers a script's requests for data of its own branch.
use crate::prelude::*;

use agent::{
    BranchReads, MAX_STORE_VALUE_BYTES, OutputHandle, ScriptContext, StoreKey, StoreOp, StoreValue,
    re_exports::{ToolCallId, TurnId},
};
use frame_protocol::{RaisedKind, SafeError, StateOperation};

use crate::{
    catalog::{ScriptCatalog, full_description, nearest},
    value,
};
use options::{DEFAULT_LIMIT, Kind, Options};

pub(super) use output::{MAX_INLINE_BODY, body};

mod listing;
mod options;
mod output;

type Answer = Result<Value, SafeError>;

/// Serves one state request. Read-only except for staging store operations.
pub(super) async fn answer(
    context: &ScriptContext<'_>,
    catalog: &ScriptCatalog,
    operation: StateOperation,
    key: String,
    value: Option<Value>,
) -> Answer {
    match operation {
        StateOperation::Load => load(context, key).await,
        StateOperation::Store => store(context, key, &value.unwrap_or(Value::None)),
        StateOperation::Delete => context
            .store()
            .stage(StoreOp::Delete {
                key: store_key(key)?,
            })
            .map(|()| Value::None)
            .map_err(|error| refused(&error)),
        StateOperation::DescribeTool => describe(context, catalog, &key),
        StateOperation::ReadOutput => read_output(context.reads(), &key, value).await,
    }
}

async fn load(context: &ScriptContext<'_>, key: String) -> Answer {
    match context.store().load(&store_key(key)?).await {
        Ok(None) => Ok(Value::None),
        Ok(Some(stored)) => value::from_stored(stored.as_bytes())
            .map_err(|error| raise(RaisedKind::Runtime, error.to_string())),
        Err(error) => Err(refused(&error)),
    }
}

fn store(context: &ScriptContext<'_>, key: String, value: &Value) -> Answer {
    let bytes =
        value::to_stored(value).map_err(|error| raise(RaisedKind::Value, error.to_string()))?;
    let size = bytes.len();
    let value = StoreValue::try_new(bytes).map_err(|_error| {
        raise(
            RaisedKind::Value,
            format!(
                "the value is {size} bytes and the limit is {MAX_STORE_VALUE_BYTES}; store a summary or write a workspace file"
            ),
        )
    })?;
    context
        .store()
        .stage(StoreOp::Put {
            key: store_key(key)?,
            value,
        })
        .map(|()| Value::None)
        .map_err(|error| refused(&error))
}

fn store_key(key: String) -> Result<StoreKey, SafeError> {
    StoreKey::try_new(key).map_err(|_error| {
        raise(
            RaisedKind::Value,
            format!(
                "a store key must have 1 to {} bytes and no control characters",
                agent::MAX_STORE_KEY_BYTES
            ),
        )
    })
}

fn describe(context: &ScriptContext<'_>, catalog: &ScriptCatalog, name: &str) -> Answer {
    if catalog.contains(name)
        && let Some(tool) = context.callables().get(name)
    {
        return Ok(Value::String(full_description(tool)));
    }
    let omitted = catalog.omitted().iter().find(|tool| tool.name() == name);
    let message = match omitted {
        Some(tool) => format!("`{name}` cannot be called from scripts: {}", tool.reason()),
        None => {
            let near = nearest(name, catalog.names().iter().map(String::as_str), 5);
            if near.is_empty() {
                format!("there is no tool `{name}`")
            } else {
                format!("there is no tool `{name}`; similar: {}", near.join(", "))
            }
        }
    };
    Err(raise(RaisedKind::Value, message))
}

async fn read_output(reads: &dyn BranchReads, id: &str, options: Option<Value>) -> Answer {
    let options = Options::parse(options)?;
    let budget = u32::try_from(options.limit.unwrap_or(DEFAULT_LIMIT)).unwrap_or(u32::MAX);
    let cursor = options.cursor.as_ref();
    let page = match options.kind {
        Kind::Output => {
            let handle = call(id, "read_output takes a call id, as in result[\"call_id\"]")?;
            return output::page(reads, handle, options.offset, options.limit).await;
        }
        Kind::Calls => {
            let script = call(id, "kind=\"calls\" takes the call id of a script")?;
            reads.read_calls(script, cursor, budget).await
        }
        Kind::Scripts => {
            let turn = id
                .parse::<TurnId>()
                .map_err(|_error| raise(RaisedKind::Value, "kind=\"scripts\" takes a turn id"))?;
            reads.read_scripts(turn, cursor, budget).await
        }
    };
    page.map(listing::page).map_err(|error| refused(&error))
}

fn call(id: &str, expected: &str) -> Result<OutputHandle, SafeError> {
    id.parse::<ToolCallId>()
        .map(OutputHandle::grant)
        .map_err(|_error| raise(RaisedKind::Value, expected))
}

fn map<const N: usize>(fields: [(&str, Value); N]) -> Value {
    let fields = fields.into_iter();
    Value::Map(
        fields
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

fn integer(value: u64) -> Value {
    i64::try_from(value).map_or(Value::None, Value::Integer)
}

/// Turns a port's refusal into an exception the script can catch.
fn refused(error: &agent::Error) -> SafeError {
    let kind = if error.kind() == agent::ErrorKind::InvalidRequest {
        RaisedKind::Value
    } else {
        RaisedKind::Runtime
    };
    raise(kind, error.message())
}

pub(super) fn raise(kind: RaisedKind, message: impl Into<String>) -> SafeError {
    SafeError {
        kind,
        message: message.into(),
    }
}
