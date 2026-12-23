#![allow(
    clippy::assertions_on_result_states,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    reason = "test assertions and fixtures"
)]
use crate::prelude::*;

use std::time::Duration;

use agent::{
    BodyKind, Effect, FieldDecl, FieldType, FieldValue, ItemType, OutputKind, Presence, RecordDecl,
    Records, ScriptResult, ToolDeadlines, ToolName, ToolSignature, Truncation,
    re_exports::ToolCallId,
};
use frame_protocol::MAX_STORED_LEVELS;

use super::{Body, build, from_stored, to_stored};

fn field(name: &str, ty: FieldType, presence: Presence) -> FieldDecl {
    FieldDecl::try_new(name, ty, presence, None, "").unwrap()
}

/// A tool whose results have a list of `columns` integers per row.
fn tool(columns: usize, body: BodyKind) -> ToolDescriptor {
    let row = (0..columns).map(|n| field(&format!("c{n}"), FieldType::Int, Presence::Required));
    let row = RecordDecl::try_new("row", row.collect()).unwrap();
    let output = vec![
        field(
            "rows",
            FieldType::List(ItemType::Record(row)),
            Presence::Required,
        ),
        field("names", FieldType::List(ItemType::Text), Presence::Optional),
        field("note", FieldType::Text, Presence::Optional),
    ];
    ToolDescriptor::try_new(
        ToolName::try_new("look").unwrap(),
        "looks",
        r#"{"type":"object"}"#,
        Effect::ReadWorkspace.into(),
        ToolDeadlines::try_new(Duration::from_secs(1), Duration::from_secs(1)).unwrap(),
        OutputKind::Text,
    )
    .unwrap()
    .with_signature(ToolSignature::try_new(Vec::new(), output, body).unwrap())
}

fn rows(columns: usize, count: usize) -> FieldValue {
    let mut records = Records::new((0..columns).map(|n| format!("c{n}")));
    for _ in 0..count {
        records.push(vec![FieldValue::Int(7); columns]).unwrap();
    }
    FieldValue::Records(records)
}

fn result(value: FieldValue) -> ScriptResult {
    let result = ScriptResult::new(Truncation::Complete);
    result.with_field("rows", value).unwrap()
}

fn text(text: &str) -> Value {
    Value::String(text.to_owned())
}

#[test]
fn a_result_becomes_one_dict_of_structure_and_text() {
    let id = ToolCallId::from_bytes([1; 16]);
    let value = result(rows(1, 1)).with_cut_fields();
    let value = value.with_reason("match_limit").unwrap();
    let names = FieldValue::List(vec![FieldValue::Text("a".to_owned())]);
    let value = value.with_field("names", names).unwrap();
    let body = || Body {
        text: "all".to_owned(),
        ..Body::default()
    };
    let expected = |has_text: bool| {
        let mut fields = vec![
            ("call_id", text(&id.to_string())),
            ("truncated", Value::Bool(true)),
            ("reason", text("match_limit")),
            (
                "rows",
                Value::List(vec![Value::Map(vec![("c0".to_owned(), Value::Integer(7))])]),
            ),
            ("names", Value::List(vec![text("a")])),
            ("note", Value::None),
        ];
        fields.extend(has_text.then(|| ("text", text("all"))));
        Value::Map(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    };
    for (kind, has_text) in [(BodyKind::Text, true), (BodyKind::Kept, false)] {
        let built = build(&tool(1, kind), id, Some(&value), body()).unwrap();
        assert_eq!(built, expected(has_text));
    }
}

#[test]
fn text_that_is_cut_or_altered_says_so() {
    let id = ToolCallId::from_bytes([1; 16]);
    let value = result(rows(1, 0));
    for (cut, lossy, reason) in [
        (false, false, Value::None),
        (false, true, text("invalid_utf8")),
        (true, true, text("text_limit")),
    ] {
        let body = Body {
            text: String::new(),
            cut,
            lossy,
        };
        let built = build(&tool(1, BodyKind::Text), id, Some(&value), body).unwrap();
        let Value::Map(fields) = built else {
            return;
        };
        assert_eq!(fields[1], ("truncated".to_owned(), Value::Bool(cut)));
        assert_eq!(fields[2], ("reason".to_owned(), reason));
    }
}

#[test]
fn a_wrong_shape_or_too_many_items_is_an_error() {
    let id = ToolCallId::from_bytes([1; 16]);
    let build = |columns, value| {
        let tool = tool(columns, BodyKind::Kept);
        build(&tool, id, Some(&result(value)), Body::default())
    };
    build(2, rows(2, 5000)).unwrap();
    for (columns, value, said) in [
        (2, rows(1, 1), "declared shape"),
        (1, FieldValue::Null, "declared shape"),
        (9, rows(9, 5000), "too many items"),
    ] {
        let error = build(columns, value).unwrap_err().to_string();
        assert!(error.contains(said), "{error}");
    }
}

#[test]
fn stored_values_round_trip_exactly() {
    let value = Value::Map(vec![
        ("z".to_owned(), Value::FloatBits(0.1_f64.to_bits())),
        ("a".to_owned(), Value::FloatBits(1e300_f64.to_bits())),
        ("whole".to_owned(), Value::FloatBits(2.0_f64.to_bits())),
        ("minus".to_owned(), Value::FloatBits((-0.0_f64).to_bits())),
        (
            "list".to_owned(),
            Value::List(vec![
                Value::None,
                Value::Bool(true),
                Value::Integer(9_007_199_254_740_991),
                Value::String("é\n".to_owned()),
                Value::Map(Vec::new()),
            ]),
        ),
    ]);
    let bytes = to_stored(&value).unwrap();
    assert_eq!(from_stored(&bytes).unwrap(), value);
    // The actor accepts only its own re-encoding.
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(serde_json::to_vec(&json).unwrap(), bytes);
}

#[test]
fn unstorable_values_are_refused() {
    let nan = Value::FloatBits(f64::NAN.to_bits());
    assert!(to_stored(&nan).is_err());
    let mut deep = Value::None;
    for _ in 0..MAX_STORED_LEVELS {
        deep = Value::List(vec![deep]);
    }
    assert!(to_stored(&deep).is_err());
    let Value::List(mut inner) = deep else {
        return;
    };
    let fits = inner.pop().unwrap();
    assert_eq!(from_stored(&to_stored(&fits).unwrap()).unwrap(), fits);
}

#[test]
fn foreign_stored_bytes_are_refused() {
    for bytes in [
        "[1]",
        r#"{"list":[1],"dict":[]}"#,
        r#"{"set":[1]}"#,
        r#"{"dict":[["k"]]}"#,
        r#"{"dict":[[1,2]]}"#,
        "9007199254740993",
        "",
    ] {
        assert!(from_stored(bytes.as_bytes()).is_err(), "{bytes}");
    }
}
