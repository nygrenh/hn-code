//! The catalogue source over loopback HTTP.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "test assertions and fixtures"
)]
use agent::{ErrorKind, ModelCatalogSource, re_exports::CancellationToken};
use hn_code_agent_openrouter::{MAX_CATALOG_BODY_BYTES, OpenRouterCatalog, model_catalog_source};
use httpmock::{Method::GET, MockServer};
use serde_json::json;
use std::time::Duration;
use tokio::time::timeout;

const FIXTURE_TIMEOUT: Duration = Duration::from_secs(10);
const PATH: &str = "/api/v1/models";

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<OpenRouterCatalog>();
};

fn body() -> String {
    json!({"data": [
        {"id": "a/one", "name": "One", "created": 1, "pricing": {"prompt": "0.000001", "completion": "-1"}},
        {"id": "a/bad", "name": "Bad", "created": 1, "pricing": {"prompt": "nope", "completion": "0"}},
    ], "total_count": 2, "links": {"next": null}})
    .to_string()
}

async fn fetch(server: &MockServer) -> Result<agent::ModelCatalog, agent::Error> {
    let source = model_catalog_source(Some(&format!("{}/api/v1", server.base_url()))).unwrap();
    timeout(FIXTURE_TIMEOUT, source.fetch(CancellationToken::new()))
        .await
        .expect("fetch deadline")
}

#[tokio::test]
async fn fetch_is_unauthenticated_filters_text_and_skips_bad_entries() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(GET)
                .path(PATH)
                .query_param("output_modalities", "text")
                .header("x-openrouter-title", "hn-code")
                .header_missing("authorization");
            then.status(200).body(body());
        })
        .await;
    let catalog = fetch(&server).await.unwrap();
    mock.assert_async().await;
    assert_eq!(catalog.models().len(), 1);
    assert_eq!(catalog.models()[0].id.as_str(), "a/one");
    assert_eq!(catalog.skipped(), 1);
}

#[tokio::test]
async fn failures_are_classified() {
    let cases = [
        (500, "{}".to_owned(), ErrorKind::Unavailable),
        (
            429,
            "{}".to_owned(),
            ErrorKind::RateLimited { retry_after: None },
        ),
        (200, "{\"data\":{}}".to_owned(), ErrorKind::InvalidResponse),
        (
            200,
            "x".repeat(MAX_CATALOG_BODY_BYTES + 1),
            ErrorKind::InvalidResponse,
        ),
    ];
    for (status, body, expected) in cases {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path(PATH);
                then.status(status).body(body);
            })
            .await;
        assert_eq!(
            fetch(&server).await.unwrap_err().kind(),
            expected,
            "{status}"
        );
    }
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let server = MockServer::start_async().await;
    let target = server
        .mock_async(|when, then| {
            when.path("/elsewhere");
            then.status(200).body(body());
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(PATH);
            then.status(302).header("location", "/elsewhere");
        })
        .await;
    assert_eq!(
        fetch(&server).await.unwrap_err().kind(),
        ErrorKind::InvalidResponse
    );
    assert_eq!(target.calls_async().await, 0);
}

#[tokio::test]
async fn a_fired_token_cancels_the_fetch() {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(GET).path(PATH);
            then.status(200).delay(Duration::from_secs(30)).body(body());
        })
        .await;
    let source =
        OpenRouterCatalog::try_new(Some(&format!("{}/api/v1", server.base_url()))).unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let error = timeout(FIXTURE_TIMEOUT, source.fetch(cancel))
        .await
        .expect("cancel deadline")
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
}

#[test]
fn an_invalid_base_url_is_rejected() {
    let error = OpenRouterCatalog::try_new(Some("ftp://example.com")).unwrap_err();
    assert_eq!(
        error.kind(),
        hn_code_agent_openrouter::ErrorKind::InvalidConfig
    );
}
