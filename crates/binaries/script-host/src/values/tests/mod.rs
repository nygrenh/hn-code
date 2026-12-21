use crate::prelude::*;

use frame_protocol::Value;
use monty_types::MontyObject;

use super::{Export, import, json};

#[test]
fn map_order_and_type_survive_boundary() {
    let value = Value::Map(vec![
        ("z".into(), Value::Bool(true)),
        ("a".into(), Value::Integer(1)),
    ]);
    assert_eq!(json(&value).expect("encode"), br#"{"z":true,"a":1}"#);
    let object = import(value.clone());
    assert_eq!(
        Export::new(1024).value(object.as_ref()).expect("convert"),
        value
    );
}

#[test]
fn rejects_unsupported_values_and_budget_overrun() {
    for value in [
        MontyObject::bytes(vec![0]),
        MontyObject::int(i64::MAX),
        MontyObject::float(f64::INFINITY),
    ] {
        let error = Export::new(1024)
            .value(value.as_ref())
            .expect_err("unsupported");
        assert_eq!(error.kind(), ErrorKind::Value);
    }
    let value = MontyObject::string("a".repeat(128));
    Export::new(32).value(value.as_ref()).expect_err("budget");
}
