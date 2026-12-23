//! Conversion between native results, stored values and helper values.
use crate::prelude::*;

use agent::{
    BodyKind, FieldValue, ScriptResult, ToolSignature, Truncation, re_exports::ToolCallId,
};
use frame_protocol::{MAX_STORED_LEVELS, MAX_VALUE_TOKENS};
use serde_json::{Value as Json, json};

const MAX_INTEGER: i64 = 9_007_199_254_740_991;

/// Reason of a result whose text is longer than a script gets.
pub(crate) const TEXT_LIMIT: &str = "text_limit";
/// Reason of a cut result whose tool gave none.
const UNKNOWN_LIMIT: &str = "unknown_limit";
/// Reason of a whole text in which invalid UTF-8 was replaced.
pub(crate) const INVALID_UTF8: &str = "invalid_utf8";

/// The text of a result, as far as it is loaded.
#[derive(Debug, Default)]
pub(crate) struct Body {
    pub(crate) text: String,
    /// Whether the stored text goes on.
    pub(crate) cut: bool,
    /// Whether invalid UTF-8 was replaced.
    pub(crate) lossy: bool,
}

/// Whether a script gets the text of `tool`'s results.
pub(crate) fn has_text(tool: &ToolDescriptor) -> bool {
    tool.signature()
        .is_none_or(|signature| signature.body() == BodyKind::Text)
}

/// Whether requested data is missing from `result` or its `body`.
pub(crate) fn is_truncated(result: Option<&ScriptResult>, body: &Body) -> bool {
    body.cut || result.is_some_and(|result| result.truncation() == Truncation::Truncated)
}

/// The `reason` a result has: the limit that cut it, or what else is wrong with it.
pub(crate) fn reason<'a>(result: Option<&'a ScriptResult>, body: &Body) -> Option<&'a str> {
    let told = result.and_then(ScriptResult::reason);
    if result.is_some_and(|result| result.truncation() == Truncation::Truncated) {
        return told.or(Some(UNKNOWN_LIMIT));
    }
    if body.cut {
        return Some(TEXT_LIMIT);
    }
    told.or(body.lossy.then_some(INVALID_UTF8))
}

/// Builds the dict a call returns from its structure and its text.
///
/// Every declared field is present, absent ones as `None`.
///
/// # Errors
///
/// [`ErrorKind::InvalidValue`] when `result` does not have the declared shape, or the dict is
/// too large for the helper.
pub(crate) fn build(
    tool: &ToolDescriptor,
    call_id: ToolCallId,
    result: Option<&ScriptResult>,
    body: Body,
) -> Result<Value, Error> {
    let reason = reason(result, &body).map_or(Value::None, |text| Value::String(text.to_owned()));
    let mut fields = vec![
        ("call_id".to_owned(), Value::String(call_id.to_string())),
        (
            "truncated".to_owned(),
            Value::Bool(is_truncated(result, &body)),
        ),
        ("reason".to_owned(), reason),
    ];
    match tool.signature() {
        Some(signature) => fields.extend(declared(signature, result)?),
        None => {
            for (name, value) in result.into_iter().flat_map(ScriptResult::fields) {
                // The engine's own fields win over an undeclared one.
                if !fields.iter().any(|(existing, _)| existing == name) {
                    fields.push((name.clone(), converted(value)?));
                }
            }
        }
    }
    if has_text(tool) {
        let key = crate::catalog::body_key(tool);
        fields.retain(|(existing, _)| existing != key);
        fields.push((key.to_owned(), Value::String(body.text)));
    }
    let value = Value::Map(fields);
    if value.tokens() > MAX_VALUE_TOKENS {
        return Err(script_err!(InvalidValue, "the result has too many items"));
    }
    Ok(value)
}

fn declared(
    signature: &ToolSignature,
    result: Option<&ScriptResult>,
) -> Result<Vec<(String, Value)>, Error> {
    if let Some(result) = result {
        signature.check(result).map_err(|error| {
            script_err!(
                InvalidValue,
                "the result is not of the declared shape",
                error
            )
        })?;
    }
    signature
        .output()
        .iter()
        .map(|field| {
            let value = result.and_then(|result| result.field(field.name()));
            Ok((
                field.name().to_owned(),
                value.map_or(Ok(Value::None), converted)?,
            ))
        })
        .collect()
}

fn converted(value: &FieldValue) -> Result<Value, Error> {
    match value {
        FieldValue::Null => Ok(Value::None),
        FieldValue::Bool(value) => Ok(Value::Bool(*value)),
        FieldValue::Int(value) if (-MAX_INTEGER..=MAX_INTEGER).contains(value) => {
            Ok(Value::Integer(*value))
        }
        FieldValue::Int(_) => Err(script_err!(
            InvalidValue,
            "a result integer exceeds the exact range"
        )),
        FieldValue::Text(value) => Ok(Value::String(value.clone())),
        FieldValue::List(items) => items
            .iter()
            .map(converted)
            .collect::<Result<_, _>>()
            .map(Value::List),
        FieldValue::Records(records) => records
            .rows()
            .iter()
            .map(|row| {
                let cells = records.names().iter().zip(row);
                cells
                    .map(|(name, value)| Ok((name.clone(), converted(value)?)))
                    .collect::<Result<_, Error>>()
                    .map(Value::Map)
            })
            .collect::<Result<_, _>>()
            .map(Value::List),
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
