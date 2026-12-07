//! Non-bootstrap DTOs reject unknown JSON fields, including in enum struct variants.
use hn_code_protocol::*;

#[test]
fn deny_variant_rejects_an_unknown_field() {
    serde_json::from_str::<Decision>(r#"{"Deny":{"reason":"no"}}"#).expect("known fields parse");
    serde_json::from_str::<Decision>(r#"{"Deny":{"reason":"no","extra":1}}"#)
        .expect_err("unknown field in a struct variant");
}

#[test]
fn provider_settings_and_catalogue_dtos_reject_an_unknown_field() {
    let mut settings = serde_json::to_value(OpenRouterSettingsW::default()).expect("json");
    serde_json::from_value::<OpenRouterSettingsW>(settings.clone()).expect("known fields parse");
    settings["region"] = serde_json::json!("eu");
    serde_json::from_value::<OpenRouterSettingsW>(settings).expect_err("unknown settings field");

    let mut reasoning = serde_json::to_value(ReasoningW::default()).expect("json");
    reasoning["max_tokens"] = serde_json::json!(1);
    serde_json::from_value::<ReasoningW>(reasoning).expect_err("unknown reasoning field");

    let mut model = serde_json::to_value(crate::samples::model_info()).expect("json");
    serde_json::from_value::<ModelInfoW>(model.clone()).expect("known fields parse");
    model["description"] = serde_json::json!("x");
    serde_json::from_value::<ModelInfoW>(model).expect_err("unknown model field");
}

#[test]
fn message_content_inline_rejects_an_unknown_field() {
    serde_json::from_str::<MessageContent>(r#"{"Inline":{"markdown":"hi"}}"#)
        .expect("known fields parse");
    serde_json::from_str::<MessageContent>(r#"{"Inline":{"markdown":"hi","extra":1}}"#)
        .expect_err("unknown field in a struct variant");
}
