//! Conversion between native results, stored values and helper values.
use crate::prelude::*;

use agent::{BodyKind, FieldValue, SubCallOutcome, Truncation};
use frame_protocol::MAX_STORED_LEVELS;
use serde_json::{Value as Json, json};

const MAX_INTEGER: i64 = 9_007_199_254_740_991;

/// The text of a result, as far as it is loaded.
#[derive(Debug, Default)]
pub(crate) struct Body {
    pub(crate) text: String,
    /// Whether the stored text goes on.
    pub(crate) cut: bool,
}

/// Builds what the script receives: every declared field, absent ones as `None`.
pub(crate) fn result(
    tool: &ToolDescriptor,
    outcome: &SubCallOutcome,
    body: Body,
) -> Result<Value, Error> {
    let mut fields = vec![(
        "call_id".to_owned(),
        Value::String(outcome.call_id().to_string()),
    )];
    let result = outcome.result();
    if let Some(signature) = tool.signature() {
        for field in signature.output() {
            let value = result.and_then(|result| result.field(field.name()));
            fields.push((field.name().to_owned(), scalar(value)?));
        }
    } else if let Some(result) = result {
        for (name, value) in result.fields() {
            fields.push((name.clone(), scalar(Some(value))?));
        }
    }
    let has_body = tool
        .signature()
        .is_none_or(|signature| signature.body() == BodyKind::Text);
    if has_body {
        fields.push((
            crate::catalog::body_key(tool).to_owned(),
            Value::String(body.text),
        ));
    }
    let output_ref = outcome.output_ref().map_or(Value::None, |handle| {
        Value::String(handle.call_id().to_string())
    });
    let truncated =
        body.cut || result.is_some_and(|result| result.truncation() == Truncation::Truncated);
    for (name, value) in [
        ("output_ref", output_ref),
        ("truncated", Value::Bool(truncated)),
    ] {
        fields.retain(|(existing, _)| existing != name);
        fields.push((name.to_owned(), value));
    }
    Ok(Value::Map(fields))
}

fn scalar(value: Option<&FieldValue>) -> Result<Value, Error> {
    match value {
        None | Some(FieldValue::Null) => Ok(Value::None),
        Some(FieldValue::Bool(value)) => Ok(Value::Bool(*value)),
        Some(FieldValue::Int(value)) if (-MAX_INTEGER..=MAX_INTEGER).contains(value) => {
            Ok(Value::Integer(*value))
        }
        Some(FieldValue::Int(_)) => Err(script_err!(
            InvalidValue,
            "a result integer exceeds the exact range"
        )),
        Some(FieldValue::Text(value)) => Ok(Value::String(value.clone())),
    }
}

/// Encodes a value in the store's canonical form, which tags containers to keep key order.
pub(crate) fn to_stored(value: &Value) -> Result<Vec<u8>, Error> {
    serde_json::to_vec(&tagged(value, 0)?)
        .map_err(|error| script_err!(InvalidValue, "cannot encode the stored value", error))
}

fn tagged(value: &Value, depth: usize) -> Result<Json, Error> {
    if depth >= MAX_STORED_LEVELS {
        return Err(script_err!(InvalidValue, "a stored value nests too deeply"));
    }
    Ok(match value {
        Value::None => Json::Null,
        Value::Bool(value) => json!(value),
        Value::Integer(value) => json!(value),
        Value::FloatBits(bits) => serde_json::Number::from_f64(f64::from_bits(*bits))
            .map(Json::Number)
            .ok_or_else(|| script_err!(InvalidValue, "a stored float is not finite"))?,
        Value::String(value) => json!(value),
        Value::List(items) => {
            let items = items
                .iter()
                .map(|item| tagged(item, depth + 1))
                .collect::<Result<Vec<_>, _>>()?;
            json!({ "list": items })
        }
        Value::Map(items) => {
            let items = items
                .iter()
                .map(|(key, item)| Ok(json!([key, tagged(item, depth + 1)?])))
                .collect::<Result<Vec<_>, Error>>()?;
            json!({ "dict": items })
        }
    })
}

/// Decodes a stored value.
pub(crate) fn from_stored(bytes: &[u8]) -> Result<Value, Error> {
    let value = serde_json::from_slice(bytes)
        .map_err(|error| script_err!(InvalidValue, "the stored value is not json", error))?;
    untagged(value)
}

fn untagged(value: Json) -> Result<Value, Error> {
    let bad = || script_err!(InvalidValue, "the stored value is malformed");
    match value {
        Json::Null => Ok(Value::None),
        Json::Bool(value) => Ok(Value::Bool(value)),
        Json::Number(number) => match (number.as_i64(), number.as_f64()) {
            (Some(value), _) if (-MAX_INTEGER..=MAX_INTEGER).contains(&value) => {
                Ok(Value::Integer(value))
            }
            (None, Some(value)) if number.is_f64() => Ok(Value::FloatBits(value.to_bits())),
            _ => Err(bad()),
        },
        Json::String(value) => Ok(Value::String(value)),
        Json::Object(object) => {
            let mut entries = object.into_iter();
            let (Some((tag, Json::Array(items))), None) = (entries.next(), entries.next()) else {
                return Err(bad());
            };
            match tag.as_str() {
                "list" => Ok(Value::List(
                    items.into_iter().map(untagged).collect::<Result<_, _>>()?,
                )),
                "dict" => items
                    .into_iter()
                    .map(|pair| {
                        let Json::Array(pair) = pair else {
                            return Err(bad());
                        };
                        let Ok([Json::String(key), value]) = <[Json; 2]>::try_from(pair) else {
                            return Err(bad());
                        };
                        Ok((key, untagged(value)?))
                    })
                    .collect::<Result<_, _>>()
                    .map(Value::Map),
                _ => Err(bad()),
            }
        }
        Json::Array(_) => Err(bad()),
    }
}

#[cfg(test)]
mod tests;
