//! Public contract of the model catalogue port.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assertions_on_result_states,
    reason = "test assertions and fixtures"
)]
use futures_util::future;
use hn_code_agent::{
    re_exports::{BoxFuture, CancellationToken, PicoUsd, Price, Timestamp},
    *,
};
use proptest::prelude::*;
use std::sync::Arc;

fn descriptor(id: &str) -> ModelDescriptor {
    ModelDescriptor {
        id: CatalogModelId::try_new(id).unwrap(),
        name: CatalogModelName::try_new("Vendor: Model").unwrap(),
        context_length: Some(200_000),
        max_completion_tokens: None,
        pricing: ModelPricing {
            prompt: Price::Fixed(PicoUsd::from_pico(3_000_000)),
            completion: Price::Free,
            input_cache_read: None,
            input_cache_write: None,
            internal_reasoning: None,
            request: Some(Price::Dynamic),
        },
        supported: [ModelParam::Tools, ModelParam::Reasoning]
            .into_iter()
            .collect(),
        reasoning: Some(ReasoningSupport {
            mandatory: false,
            efforts: ReasoningEfforts::from(ReasoningEffortName::High),
            supports_budget: true,
        }),
        input_modalities: Modality::Text.into(),
        expires_on: None,
        created: Timestamp::UNIX_EPOCH,
    }
}

struct FixedSource(ModelCatalog);

impl ModelCatalogSource for FixedSource {
    fn fetch(&self, cancel: CancellationToken) -> BoxFuture<'_, Result<ModelCatalog, Error>> {
        let result = if cancel.is_cancelled() {
            Err(Error::new(ErrorKind::Cancelled, "fetch cancelled"))
        } else {
            Ok(self.0.clone())
        };
        Box::pin(future::ready(result))
    }
}

#[tokio::test]
async fn catalog_source_is_usable_as_a_shared_trait_object() {
    let catalog = ModelCatalog::try_new(vec![descriptor("vendor/a")], 2).unwrap();
    let source: Arc<dyn ModelCatalogSource> = Arc::new(FixedSource(catalog.clone()));
    let fetched = source.fetch(CancellationToken::new()).await.unwrap();
    assert_eq!(fetched, catalog);
    assert_eq!(fetched.skipped(), 2);
    assert_eq!(fetched.models().len(), 1);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        source.fetch(cancel).await.unwrap_err().kind(),
        ErrorKind::Cancelled
    );
}

#[test]
fn catalog_accepts_its_bound_and_rejects_one_more_model() {
    let models: Vec<_> = (0..MAX_CATALOG_MODELS)
        .map(|index| descriptor(&format!("vendor/m{index}")))
        .collect();
    assert_eq!(
        ModelCatalog::try_new(models.clone(), 0)
            .unwrap()
            .into_models()
            .len(),
        MAX_CATALOG_MODELS
    );
    let mut over = models;
    over.push(descriptor("vendor/extra"));
    assert_eq!(
        ModelCatalog::try_new(over, 0).unwrap_err().kind(),
        ErrorKind::InvalidResponse
    );
}

#[test]
fn catalog_rejects_a_duplicate_model_id() {
    let models = vec![descriptor("vendor/a"), descriptor("vendor/a")];
    assert_eq!(
        ModelCatalog::try_new(models, 0).unwrap_err().kind(),
        ErrorKind::InvalidResponse
    );
}

#[test]
fn catalog_names_reject_empty_control_and_oversized_text() {
    assert!(CatalogModelId::try_new("x".repeat(MAX_CATALOG_MODEL_ID_BYTES)).is_ok());
    assert!(CatalogModelName::try_new("x".repeat(MAX_CATALOG_MODEL_NAME_BYTES)).is_ok());
    for bad in [
        String::new(),
        "a\tb".to_owned(),
        "x".repeat(MAX_CATALOG_MODEL_ID_BYTES + 1),
    ] {
        assert_eq!(
            CatalogModelId::try_new(bad.clone()).unwrap_err().kind(),
            ErrorKind::InvalidResponse
        );
        assert_eq!(
            CatalogModelName::try_new(bad).unwrap_err().kind(),
            ErrorKind::InvalidResponse
        );
    }
}

#[test]
fn flag_names_round_trip_and_unknown_names_are_ignored() {
    for param in ModelParam::ALL {
        assert_eq!(ModelParam::from_name(param.as_str()), Some(*param));
    }
    for modality in Modality::ALL {
        assert_eq!(Modality::from_name(modality.as_str()), Some(*modality));
    }
    for effort in ReasoningEffortName::ALL {
        assert_eq!(
            ReasoningEffortName::from_name(effort.as_str()),
            Some(*effort)
        );
    }
    assert_eq!(ModelParam::from_name("web_search_options"), None);
    assert_eq!(Modality::from_name("TEXT"), None);
    assert_eq!(ReasoningEffortName::from_name("none"), None);
}

#[test]
fn supported_params_subset_and_iteration_follow_bit_order() {
    let tools = SupportedParams::from(ModelParam::Tools);
    let both: SupportedParams = [ModelParam::Reasoning, ModelParam::Tools]
        .into_iter()
        .collect();
    assert!(tools.is_subset(both));
    assert!(!both.is_subset(tools));
    assert!(SupportedParams::EMPTY.is_subset(tools));
    assert!(SupportedParams::EMPTY.is_empty());
    assert_eq!(
        both.iter().collect::<Vec<_>>(),
        [ModelParam::Tools, ModelParam::Reasoning]
    );
    assert_eq!(format!("{both:?}"), "{Tools, Reasoning}");
}

#[test]
fn catalog_date_parses_iso_dates_and_rejects_invalid_ones() {
    let date: CatalogDate = "2024-02-29".parse().unwrap();
    assert_eq!((date.year(), date.month(), date.day()), (2024, 2, 29));
    assert_eq!(date.to_string(), "2024-02-29");
    assert!("2024-12-31".parse::<CatalogDate>().unwrap() > date);
    for bad in [
        "",
        "2023-02-29",
        "1900-02-29",
        "2024-13-01",
        "2024-00-10",
        "2024-04-31",
        "0000-01-01",
        "2024-1-01",
        "2024/01/01",
        "+024-01-01",
        "2024-01-01T00:00:00Z",
        "２０２４-01-01",
    ] {
        assert_eq!(
            bad.parse::<CatalogDate>().unwrap_err().kind(),
            ErrorKind::InvalidResponse,
            "{bad}"
        );
    }
}

#[test]
fn descriptor_debug_is_not_empty() {
    assert!(format!("{:?}", descriptor("vendor/a")).contains("vendor/a"));
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn ModelCatalogSource>();
    assert_send_sync::<ModelCatalog>();
    assert_send_sync::<ModelDescriptor>();
    assert_send_sync::<CatalogDate>();
};

proptest! {
    #[test]
    fn catalog_date_display_round_trips(year in 1u16..=9999, month in 1u8..=12, day in 1u8..=28) {
        let date = CatalogDate::try_new(year, month, day).unwrap();
        prop_assert_eq!(date.to_string().parse::<CatalogDate>().unwrap(), date);
    }

    #[test]
    fn catalog_date_accepts_only_canonical_text(text in "[0-9+-]{0,12}|.{0,16}") {
        if let Ok(date) = text.parse::<CatalogDate>() {
            prop_assert_eq!(date.to_string(), text);
        }
    }
}
