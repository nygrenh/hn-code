#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assertions_on_result_states,
    reason = "test assertions and fixtures"
)]
use futures_util::stream;
use hn_code_agent::{
    CatalogModelId, ChatRequest, Error, ErrorKind, LocalModel, ModelEvent, ModelProvider,
    ProviderCaps, ReasoningReplay,
    re_exports::{BoxStream, CancellationToken},
};

#[test]
fn local_model_accepts_a_missing_or_positive_window() {
    let id = CatalogModelId::try_new("qwen4-local").unwrap();
    assert_eq!(
        LocalModel::try_new(id.clone(), None)
            .unwrap()
            .context_window_tokens(),
        None
    );

    let model = LocalModel::try_new(id.clone(), Some(262_144)).unwrap();
    assert_eq!(model.id(), &id);
    assert_eq!(model.context_window_tokens(), Some(262_144));
}

#[test]
fn local_model_rejects_a_zero_window() {
    let id = CatalogModelId::try_new("qwen4-local").unwrap();
    assert_eq!(
        LocalModel::try_new(id, Some(0)).unwrap_err().kind(),
        ErrorKind::InvalidResponse
    );
}

#[test]
fn local_model_debug_contains_its_validated_values() {
    let id = CatalogModelId::try_new("qwen4-local").unwrap();
    let model = LocalModel::try_new(id, Some(262_144)).unwrap();
    let debug = format!("{model:?}");
    assert!(debug.contains("qwen4-local"));
    assert!(debug.contains("262144"));
}

struct NoDiscovery;

impl ModelProvider for NoDiscovery {
    fn stream<'a>(
        &'a self,
        _request: ChatRequest,
        _cancel: CancellationToken,
    ) -> BoxStream<'a, Result<ModelEvent, Error>> {
        Box::pin(stream::empty())
    }

    fn capabilities(&self) -> ProviderCaps {
        ProviderCaps {
            tool_calls: false,
            thinking: false,
            reasoning_replay: ReasoningReplay::NotRequired,
            replay_format: None,
        }
    }
}

#[tokio::test]
async fn model_provider_default_is_object_safe_and_reports_no_discovery() {
    let provider: &dyn ModelProvider = &NoDiscovery;
    assert!(
        provider
            .local_models(CancellationToken::new())
            .await
            .unwrap()
            .is_none()
    );
}
