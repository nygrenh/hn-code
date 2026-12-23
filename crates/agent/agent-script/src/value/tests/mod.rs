#![allow(
    clippy::assertions_on_result_states,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    reason = "test assertions and fixtures"
)]
use crate::prelude::*;

use frame_protocol::MAX_STORED_LEVELS;

use super::{from_stored, to_stored};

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
