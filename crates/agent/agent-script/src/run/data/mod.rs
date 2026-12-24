//! Answers a script's requests for data of its own branch.
use crate::prelude::*;

use agent::{MAX_STORE_VALUE_BYTES, ScriptContext, StoreKey, StoreOp, StoreValue};
use frame_protocol::{RaisedKind, SafeError, StateOperation};

use crate::{
    catalog::{ScriptCatalog, full_description, nearest},
    value,
};
pub(super) use output::{body, body_size, load as load_text};
pub(crate) use recall::Recalls;

mod find;
mod options;
mod output;
mod recall;
mod recent;

type Answer = Result<Value, SafeError>;

/// Serves one state request. Read-only except for staging store operations.
pub(super) async fn answer(
    context: &ScriptContext<'_>,
    catalog: &ScriptCatalog,
    operation: StateOperation,
    key: String,
    value: Option<Value>,
    recalls: &mut Recalls,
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
        StateOperation::ReadOutput => output::page(context.reads(), &key, value).await,
        StateOperation::Recall => recall::recall(context, &key, recalls).await,
        StateOperation::RecentCalls => recent::recent_calls(context, value).await,
        StateOperation::ProposePlan => propose(context, &key, value),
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

fn propose(context: &ScriptContext<'_>, title: &str, plan: Option<Value>) -> Answer {
    let Some(proposals) = context.proposals() else {
        return Err(raise(
            RaisedKind::Runtime,
            "plans can be proposed only in \"Plan first\" mode, and this turn is in another mode",
        ));
    };
    let Some(Value::String(plan)) = plan else {
        return Err(raise(RaisedKind::Type, "the plan must be a string"));
    };
    proposals
        .propose(title, &plan)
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
    if catalog.refused().iter().any(|tool| tool == name) {
        let message = format!("`{name}` is not permitted in this mode");
        return Err(raise(RaisedKind::Value, message));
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
