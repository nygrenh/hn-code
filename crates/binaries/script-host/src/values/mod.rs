use crate::prelude::*;

use std::collections::BTreeSet;

use frame_protocol::{MAX_STORED_LEVELS, Value};
use monty_types::{
    CallArgs, MontyObject, ObjectRef,
    unstable::{self, MontyNode},
};
use serde::{
    Serialize, Serializer,
    ser::{SerializeMap, SerializeSeq},
};

const MAX_DEPTH: usize = 64;
const MAX_INTEGER: i64 = 9_007_199_254_740_991;
const MAX_ARGS: usize = 8 * 1024 * 1024;

/// The value budget charges every visited node, including shared subgraphs.
pub(crate) struct Export {
    remaining: usize,
    levels: usize,
}

impl Export {
    pub(crate) const fn new(limit: usize) -> Self {
        Self {
            remaining: limit,
            levels: MAX_DEPTH,
        }
    }

    /// A budget for `store`, whose values may nest less deeply.
    pub(crate) const fn stored(limit: usize) -> Self {
        Self {
            remaining: limit,
            levels: MAX_STORED_LEVELS,
        }
    }

    fn charge(&mut self, bytes: usize) -> Result<(), Error> {
        self.remaining = self
            .remaining
            .checked_sub(bytes)
            .ok_or_else(|| host_err!(Value, "value exceeds export budget"))?;
        Ok(())
    }

    pub(crate) fn value(&mut self, value: ObjectRef<'_>) -> Result<Value, Error> {
        self.convert(value, 0)
    }

    fn convert(&mut self, value: ObjectRef<'_>, depth: usize) -> Result<Value, Error> {
        if depth >= self.levels {
            return Err(host_err!(
                Nesting,
                format!(
                    "the value nests deeper than {} levels; flatten it or pass json.dumps(value)",
                    self.levels
                )
            ));
        }
        self.charge(16)?;
        match unstable::node(value) {
            MontyNode::None => Ok(Value::None),
            MontyNode::Bool(v) => Ok(Value::Bool(*v)),
            MontyNode::Int(v) if (-MAX_INTEGER..=MAX_INTEGER).contains(v) => Ok(Value::Integer(*v)),
            MontyNode::Float(v) if v.is_finite() => Ok(Value::FloatBits(v.to_bits())),
            MontyNode::String(v) => {
                self.charge(v.len())?;
                Ok(Value::String(v.clone()))
            }
            MontyNode::List(ids) | MontyNode::Tuple(ids) => {
                if ids.len() > self.remaining / 16 {
                    return Err(host_err!(Value, "value exceeds export budget"));
                }
                let items = ids
                    .iter()
                    .map(|id| self.convert(unstable::child(value, *id), depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Value::List(items))
            }
            MontyNode::Dict(pairs) => {
                if pairs.len() > self.remaining / 16 {
                    return Err(host_err!(Value, "value exceeds export budget"));
                }
                let mut items = Vec::with_capacity(pairs.len());
                let mut keys = BTreeSet::new();
                for (key, item) in pairs {
                    let key = unstable::child(value, *key)
                        .as_str()
                        .ok_or_else(|| host_err!(Value, "dictionary keys must be strings"))?;
                    self.charge(key.len())?;
                    if !keys.insert(key) {
                        return Err(host_err!(Value, "duplicate dictionary key"));
                    }
                    items.push((
                        key.to_owned(),
                        self.convert(unstable::child(value, *item), depth + 1)?,
                    ));
                }
                Ok(Value::Map(items))
            }
            MontyNode::Cycle(_) => Err(host_err!(Value, "cyclic values are not supported")),
            MontyNode::Repr(_) => Err(host_err!(
                Value,
                "unsupported runtime value; check whether await is missing"
            )),
            MontyNode::Int(_) | MontyNode::BigInt(_) | MontyNode::Float(_) => Err(host_err!(
                Value,
                "number is outside the interoperable range"
            )),
            _ => Err(host_err!(
                Value,
                format!("unsupported value type {}", value.type_name())
            )),
        }
    }
}

/// The text of a `pathlib.Path`.
pub(crate) fn path_text(value: ObjectRef<'_>) -> Option<&str> {
    match unstable::node(value) {
        MontyNode::Path(path) => Some(path),
        _ => None,
    }
}

pub(crate) fn import(value: Value) -> MontyObject {
    match value {
        Value::None => MontyObject::none(),
        Value::Bool(v) => MontyObject::bool(v),
        Value::Integer(v) => MontyObject::int(v),
        Value::FloatBits(v) => MontyObject::float(f64::from_bits(v)),
        Value::String(v) => MontyObject::string(v),
        Value::List(items) => MontyObject::list(items.into_iter().map(import)),
        Value::Map(items) => MontyObject::dict(
            items
                .into_iter()
                .map(|(key, value)| (MontyObject::string(key), import(value))),
        ),
    }
}

pub(crate) fn args_json(args: &CallArgs) -> Result<Vec<u8>, Error> {
    if args.args().next().is_some() {
        return Err(host_err!(Value, "tool arguments must be passed by keyword"));
    }
    let mut budget = Export::new(MAX_ARGS);
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for (key, value) in args.kwargs() {
        let key = key
            .as_str()
            .ok_or_else(|| host_err!(Value, "argument name must be a string"))?;
        budget.charge(key.len())?;
        if !seen.insert(key) {
            return Err(host_err!(Value, "duplicate argument name"));
        }
        items.push((key.to_owned(), budget.value(value)?));
    }
    let bytes = json(&Value::Map(items))?;
    if bytes.len() > MAX_ARGS {
        return Err(host_err!(Value, "encoded arguments exceed the tool limit"));
    }
    Ok(bytes)
}

pub(crate) fn json(value: &Value) -> Result<Vec<u8>, Error> {
    serde_json::to_vec(&Json(value))
        .map_err(|error| host_err!(Value, "cannot encode value as json", error))
}

struct Json<'a>(&'a Value);

impl Serialize for Json<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::None => serializer.serialize_none(),
            Value::Bool(v) => serializer.serialize_bool(*v),
            Value::Integer(v) => serializer.serialize_i64(*v),
            Value::FloatBits(v) => serializer.serialize_f64(f64::from_bits(*v)),
            Value::String(v) => serializer.serialize_str(v),
            Value::List(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for value in items {
                    seq.serialize_element(&Json(value))?;
                }
                seq.end()
            }
            Value::Map(items) => {
                let mut map = serializer.serialize_map(Some(items.len()))?;
                for (key, value) in items {
                    map.serialize_entry(key, &Json(value))?;
                }
                map.end()
            }
        }
    }
}

#[cfg(test)]
mod tests;
