#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use super::*;
use agent::{CatalogDate, Modality, ReasoningEffortName};

pub(crate) fn model_entry(id: &str) -> Value {
    json!({
        "id": id, "canonical_slug": id, "name": "Model", "created": 1_750_000_000,
        "description": "long text", "context_length": 200_000,
        "architecture": {"input_modalities": ["text", "image", "hologram"],
            "output_modalities": ["text"], "tokenizer": "Claude"},
        "pricing": {"prompt": "0.000003", "completion": "0.000015", "request": "0",
            "input_cache_read": "0.0000003", "web_search": "0.01"},
        "top_provider": {"is_moderated": true, "context_length": 100, "max_completion_tokens": 64_000},
        "per_request_limits": null,
        "supported_parameters": ["tools", "reasoning", "unknown_param"],
        "reasoning": {"mandatory": false, "supported_efforts": ["low", "high", "ultra"],
            "supports_max_tokens": true},
        "expiration_date": "2026-12-31",
    })
}

fn catalog_of(entries: Vec<Value>) -> Result<agent::ModelCatalog, Error> {
    parse_catalog(
        json!({"data": entries, "total_count": 1, "links": {"next": null}})
            .to_string()
            .as_bytes(),
    )
}

#[test]
fn entries_parse_into_descriptors() {
    let catalog = catalog_of(vec![model_entry("anthropic/claude")]).unwrap();
    assert_eq!(catalog.skipped(), 0);
    let model = &catalog.models()[0];
    assert_eq!(model.id.as_str(), "anthropic/claude");
    assert_eq!(model.context_length, Some(200_000));
    assert_eq!(model.max_completion_tokens, Some(64_000));
    assert_eq!(
        model.pricing.prompt,
        Price::Fixed(PicoUsd::from_pico(3_000_000))
    );
    assert_eq!(model.pricing.request, Some(Price::Free));
    assert_eq!(model.pricing.input_cache_write, None);
    assert!(model.supported.contains(ModelParam::Tools));
    assert!(model.supported.contains(ModelParam::Reasoning));
    assert!(!model.supported.contains(ModelParam::Temperature));
    assert!(model.input_modalities.contains(Modality::Image));
    let reasoning = model.reasoning.unwrap();
    assert!(reasoning.supports_budget);
    assert!(reasoning.efforts.contains(ReasoningEffortName::High));
    assert!(!reasoning.efforts.contains(ReasoningEffortName::Medium));
    assert_eq!(
        model.expires_on,
        Some(CatalogDate::try_new(2026, 12, 31).unwrap())
    );
    assert_eq!(model.created.unix_millis(), 1_750_000_000_000);
}

#[test]
fn dynamic_and_free_prices_and_minimal_entries_parse() {
    let router = json!({"id": "openrouter/auto", "name": "Auto", "created": 0,
        "pricing": {"prompt": "-1", "completion": "-1"}});
    let free = json!({"id": "x/free", "name": "Free", "created": 1,
        "pricing": {"prompt": "0", "completion": 0}, "context_length": null,
        "expiration_date": null, "top_provider": {"context_length": 8192}});
    let catalog = catalog_of(vec![router, free]).unwrap();
    let [router, free] = catalog.models() else {
        panic!("two models expected");
    };
    assert_eq!(router.pricing.prompt, Price::Dynamic);
    assert_eq!(free.pricing.completion, Price::Free);
    assert_eq!(
        free.context_length,
        Some(8192),
        "falls back to top_provider"
    );
    assert_eq!(router.reasoning, None);
}

#[test]
fn malformed_and_duplicate_entries_are_skipped_and_counted() {
    let mut bad_date = model_entry("a/bad-date");
    bad_date["expiration_date"] = json!("2026-02-30");
    let mut bad_price = model_entry("a/bad-price");
    bad_price["pricing"]["prompt"] = json!("-0.5");
    let mut long_name = model_entry("a/long-name");
    long_name["name"] = json!("n".repeat(129));
    let mut huge_context = model_entry("a/huge");
    huge_context["context_length"] = json!(u64::MAX);
    let entries = vec![
        model_entry("a/good"),
        json!("not an object"),
        json!({"id": "a/no-pricing", "name": "x", "created": 1}),
        bad_date,
        bad_price,
        long_name,
        huge_context,
        model_entry("a/good"),
    ];
    let catalog = catalog_of(entries).unwrap();
    assert_eq!(catalog.models().len(), 1);
    assert_eq!(catalog.skipped(), 7);
}

#[test]
fn malformed_envelopes_fail() {
    for body in [&b"{}"[..], b"[]", b"{\"data\":{}}", b"not json", b""] {
        assert_eq!(
            parse_catalog(body).unwrap_err().kind(),
            ErrorKind::InvalidResponse
        );
    }
}

#[test]
fn more_models_than_the_bound_fail() {
    let entries = (0..=MAX_CATALOG_MODELS)
        .map(|n| {
            json!({"id": format!("m/{n}"), "name": "m", "created": 1,
            "pricing": {"prompt": "0", "completion": "0"}})
        })
        .collect();
    assert_eq!(
        catalog_of(entries).unwrap_err().kind(),
        ErrorKind::InvalidResponse
    );
}
