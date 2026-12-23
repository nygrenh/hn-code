//! `ValueRef` for `serde_json` values, borrowed.

use hn_code_data_shape::{Mode, Node, ValueRef, describe_value};
use serde_json::Value;

/// A value or the key of an entry.
#[derive(Clone, Copy)]
pub enum JsonRef<'v> {
    Value(&'v Value),
    Key(&'v str),
}

impl<'v> ValueRef<'v> for JsonRef<'v> {
    fn node(self) -> Node<'v> {
        let value = match self {
            Self::Key(key) => return Node::Str(key),
            Self::Value(value) => value,
        };
        match value {
            Value::Null => Node::Null,
            Value::Bool(_) => Node::Bool,
            Value::Number(n) => match (n.as_i64(), n.as_f64()) {
                (Some(value), _) => Node::Int(value),
                (None, Some(value)) if n.is_f64() => Node::Float(value),
                _ => Node::BigInt,
            },
            Value::String(text) => Node::Str(text),
            Value::Array(items) => Node::List(items.len()),
            Value::Object(fields) => Node::Dict(fields.len()),
        }
    }

    fn item(self, index: usize) -> Option<Self> {
        let Self::Value(value) = self else {
            return None;
        };
        value.get(index).map(Self::Value)
    }

    fn entry(self, index: usize) -> Option<(Self, Self)> {
        let Self::Value(Value::Object(fields)) = self else {
            return None;
        };
        fields
            .iter()
            .nth(index)
            .map(|(key, value)| (Self::Key(key), Self::Value(value)))
    }
}

pub fn describe(value: &Value, mode: Mode) -> String {
    describe_value(JsonRef::Value(value), mode, &mut || false)
        .unwrap()
        .into()
}
