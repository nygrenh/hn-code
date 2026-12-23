//! Checks child arguments against a tool's JSON Schema before policy decides.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::ToolDescriptor;
use serde_json::{Map, Value};

// Deeper values are left to the tool's own parser.
const MAX_DEPTH: usize = 16;

/// Checks `args` against the schema keywords the tools use: `type`, `properties`,
/// `required`, `additionalProperties`, `items`, `enum`, `minimum` and `maximum`.
/// Other keywords are left to the tool's parser. The error text names the argument.
pub(super) fn check(descriptor: &ToolDescriptor, args: &str) -> Result<(), String> {
    let name = descriptor.name();
    let value: Value = serde_json::from_str(args)
        .map_err(|_malformed| format!("{name}: arguments are not valid JSON"))?;
    if !value.is_object() {
        return Err(format!("{name}: arguments must be a JSON object"));
    }
    let schema: Value = serde_json::from_str(descriptor.input_schema())
        .map_err(|_malformed| format!("{name} is unavailable: its schema cannot be used"))?;
    check_value(&schema, &value, "", 0).map_err(|problem| format!("{name}: {problem}"))
}

fn check_value(schema: &Value, value: &Value, path: &str, depth: usize) -> Result<(), String> {
    let Some(schema) = schema.as_object().filter(|_| depth < MAX_DEPTH) else {
        return Ok(());
    };
    let place = || {
        if path.is_empty() {
            "arguments".to_owned()
        } else {
            format!("argument '{path}'")
        }
    };
    if let Some(want) = schema.get("type")
        && !type_fits(want, value)
    {
        return Err(format!(
            "{} must be {}, not {}",
            place(),
            names(want),
            kind(value)
        ));
    }
    if let Some(Value::Array(allowed)) = schema.get("enum")
        && !allowed.contains(value)
    {
        return Err(format!("{} is not one of the allowed values", place()));
    }
    if let Some(number) = value.as_f64() {
        let bound = |key| schema.get(key).and_then(Value::as_f64);
        if let Some(min) = bound("minimum").filter(|min| number < *min) {
            return Err(format!("{} is {value}; the minimum is {min}", place()));
        }
        if let Some(max) = bound("maximum").filter(|max| number > *max) {
            return Err(format!("{} is {value}; the maximum is {max}", place()));
        }
    }
    match value {
        Value::Object(fields) => check_fields(schema, fields, path, depth),
        Value::Array(items) => match schema.get("items") {
            Some(schema) => items.iter().enumerate().try_for_each(|(index, item)| {
                check_value(schema, item, &format!("{path}[{index}]"), depth + 1)
            }),
            None => Ok(()),
        },
        _ => Ok(()),
    }
}

fn check_fields(
    schema: &Map<String, Value>,
    fields: &Map<String, Value>,
    path: &str,
    depth: usize,
) -> Result<(), String> {
    let join = |key: &str| {
        if path.is_empty() {
            key.to_owned()
        } else {
            format!("{path}.{key}")
        }
    };
    let required = schema.get("required").and_then(Value::as_array);
    let missing = required
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|key| !fields.contains_key(*key));
    if let Some(key) = missing {
        return Err(format!("missing required argument '{}'", join(key)));
    }
    let known = schema.get("properties").and_then(Value::as_object);
    for (key, value) in fields {
        match known.and_then(|known| known.get(key)) {
            Some(schema) => check_value(schema, value, &join(key), depth + 1)?,
            None if schema.get("additionalProperties") == Some(&Value::Bool(false)) => {
                let known: Vec<&str> = known
                    .into_iter()
                    .flat_map(|known| known.keys().map(String::as_str))
                    .collect();
                let shown = key.get(..key.floor_char_boundary(64)).unwrap_or_default();
                return Err(format!(
                    "unexpected argument '{}'; it takes {}",
                    join(shown),
                    known.join(", ")
                ));
            }
            None => {}
        }
    }
    Ok(())
}

fn type_fits(want: &Value, value: &Value) -> bool {
    match want {
        Value::String(name) => match name.as_str() {
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            name => kind(value) == name,
        },
        Value::Array(any) => any.iter().any(|want| type_fits(want, value)),
        _ => true,
    }
}

fn names(want: &Value) -> String {
    match want {
        Value::Array(any) => any.iter().map(names).collect::<Vec<_>>().join(" or "),
        want => want.as_str().unwrap_or("another type").to_owned(),
    }
}

const fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor() -> ToolDescriptor {
        ToolDescriptor::try_new(
            agent::ToolName::try_new("read_file").expect("name"),
            "reads",
            r#"{"type":"object","properties":{"path":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":9},"range":{"type":"object","properties":{"start":{"type":"integer"}},"required":["start"],"additionalProperties":false},"tags":{"type":"array","items":{"enum":["a"]}},"any":{"type":["string","null"]}},"required":["path"],"additionalProperties":false}"#,
            agent::Effect::ReadWorkspace.into(),
            agent::ToolDeadlines::try_new(
                std::time::Duration::from_secs(1),
                std::time::Duration::from_secs(1),
            )
            .expect("deadlines"),
            agent::OutputKind::Text,
        )
        .expect("descriptor")
    }

    #[test]
    fn arguments_are_checked_and_errors_name_them() {
        let tool = descriptor();
        for args in [
            r#"{"path":"a"}"#,
            r#"{"path":"a","limit":9,"range":{"start":1},"tags":["a"],"any":null}"#,
        ] {
            assert_eq!(check(&tool, args), Ok(()));
        }
        for (args, want) in [
            ("[]", "read_file: arguments must be a JSON object"),
            ("{", "read_file: arguments are not valid JSON"),
            ("{}", "read_file: missing required argument 'path'"),
            (
                r#"{"path":1}"#,
                "argument 'path' must be string, not number",
            ),
            (
                r#"{"path":"a","limit":0}"#,
                "argument 'limit' is 0; the minimum is 1",
            ),
            (r#"{"path":"a","limit":10}"#, "the maximum is 9"),
            (
                r#"{"path":"a","limit":1.5}"#,
                "argument 'limit' must be integer",
            ),
            (
                r#"{"path":"a","range":{}}"#,
                "missing required argument 'range.start'",
            ),
            (
                r#"{"path":"a","tags":["b"]}"#,
                "argument 'tags[0]' is not one of",
            ),
            (
                r#"{"path":"a","any":true}"#,
                "must be string or null, not boolean",
            ),
            (
                r#"{"path":"a","lines":1}"#,
                "unexpected argument 'lines'; it takes",
            ),
        ] {
            let text = check(&tool, args).expect_err(args);
            assert!(text.contains(want), "{args}: {text}");
        }
    }
}
