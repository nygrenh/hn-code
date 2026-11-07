//! Non-bootstrap DTOs reject unknown JSON fields, including in enum struct variants.
use tau_protocol::*;

#[test]
fn deny_variant_rejects_an_unknown_field() {
    serde_json::from_str::<Decision>(r#"{"Deny":{"reason":"no"}}"#).expect("known fields parse");
    serde_json::from_str::<Decision>(r#"{"Deny":{"reason":"no","extra":1}}"#)
        .expect_err("unknown field in a struct variant");
}

#[test]
fn message_content_inline_rejects_an_unknown_field() {
    serde_json::from_str::<MessageContent>(r#"{"Inline":{"markdown":"hi"}}"#)
        .expect("known fields parse");
    serde_json::from_str::<MessageContent>(r#"{"Inline":{"markdown":"hi","extra":1}}"#)
        .expect_err("unknown field in a struct variant");
}
