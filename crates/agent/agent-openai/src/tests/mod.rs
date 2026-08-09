use crate::prelude::*;

use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::sleep,
};

#[tokio::test]
async fn successful_completion_sends_private_auth_and_extracts_one_choice() {
    let secret = "sk-test-secret";
    let (base_url, request) = mock_response(
        "200 OK",
        r#"{"choices":[{"message":{"content":"hello from the model"}}]}"#,
        Some(secret),
    )
    .await;
    let config = OpenAiConfig::try_new_with_base_url(
        secret,
        "gpt-test",
        Some(base_url),
        Duration::from_secs(2),
    )
    .unwrap();
    let provider = OpenAiProvider::new(config).unwrap();
    let response = provider
        .complete(ChatRequest::try_new(RequestId::new(), "hello").unwrap())
        .await
        .unwrap();
    let request = request.await.unwrap();
    assert_eq!(response.content(), "hello from the model");
    assert!(request.contains("authorization: Bearer sk-test-secret"));
    assert!(request.contains(r#""model":"gpt-test""#));
    assert!(request.contains(r#""content":"hello""#));
}

#[tokio::test]
async fn status_errors_are_safe_and_semantic() {
    for (status, kind) in [
        ("401 Unauthorized", agent::ErrorKind::Authentication),
        ("429 Too Many Requests", agent::ErrorKind::RateLimited),
        ("500 Internal Server Error", agent::ErrorKind::Unavailable),
        ("400 Bad Request", agent::ErrorKind::RequestFailed),
    ] {
        let (base_url, request) = mock_response(status, r#"{"error":"sk-secret"}"#, None).await;
        let provider = provider_for(base_url, Duration::from_secs(2));
        let error = provider
            .complete(ChatRequest::try_new(RequestId::new(), "hello").unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), kind);
        assert!(!error.to_string().contains("sk-secret"));
        let _ = request.await.unwrap();
    }
}

#[tokio::test]
async fn malformed_and_ambiguous_responses_are_rejected() {
    for body in [
        "not json",
        r#"{"choices":[]}"#,
        r#"{"choices":[{"message":{"content":"a"}},{"message":{"content":"b"}}]}"#,
        r#"{"choices":[{"message":{"content":null}}]}"#,
    ] {
        let (base_url, request) = mock_response("200 OK", body, None).await;
        let provider = provider_for(base_url, Duration::from_secs(2));
        let error = provider
            .complete(ChatRequest::try_new(RequestId::new(), "hello").unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), agent::ErrorKind::InvalidResponse);
        let _ = request.await.unwrap();
    }
}

#[tokio::test]
async fn oversized_response_body_is_rejected_before_decode() {
    let body = format!("{{\"choices\":[]}}{}", "x".repeat(256 * 1024));
    let (base_url, request) = mock_response("200 OK", &body, None).await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let error = provider
        .complete(ChatRequest::try_new(RequestId::new(), "hello").unwrap())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), agent::ErrorKind::RequestFailed);
    assert!(!error.to_string().contains(&body));
    let _ = request.await.unwrap();
}

#[tokio::test]
async fn timeout_and_cancellation_do_not_leave_provider_work() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 1024];
        let _ = stream.read(&mut request).await;
        sleep(Duration::from_secs(1)).await;
    });
    let provider = provider_for(base_url, Duration::from_millis(30));
    let error = provider
        .complete(ChatRequest::try_new(RequestId::new(), "hello").unwrap())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), agent::ErrorKind::Timeout);
    server.await.unwrap();
}

#[test]
fn config_rejects_invalid_values_and_redacts_secrets() {
    assert!(OpenAiConfig::try_new("", "model", Duration::from_secs(1)).is_err());
    assert!(OpenAiConfig::try_new("key\nsecret", "model", Duration::from_secs(1)).is_err());
    assert!(OpenAiConfig::try_new("key", "", Duration::from_secs(1)).is_err());
    assert!(OpenAiConfig::try_new("key", "model", Duration::ZERO).is_err());
    assert!(OpenAiConfig::try_new("key", "model", Duration::from_nanos(1)).is_err());
    assert!(OpenAiConfig::try_new("key", "model", Duration::from_secs(121)).is_err());
    assert!(
        OpenAiConfig::try_new_with_base_url(
            "key",
            "model",
            Some("file:///tmp"),
            Duration::from_secs(1),
        )
        .is_err()
    );
    assert!(OpenAiConfig::try_new("key", "x".repeat(257), Duration::from_secs(1)).is_err());
    let config = OpenAiConfig::try_new("sk-super-secret", "model", Duration::from_secs(1)).unwrap();
    let debug = format!("{config:?}");
    assert!(debug.contains("REDACTED"));
    assert!(!debug.contains("sk-super-secret"));
    let provider = OpenAiProvider::new(config).unwrap();
    assert!(!format!("{provider:?}").contains("sk-super-secret"));
    let _provider: Arc<dyn ModelProvider> =
        model_provider(OpenAiConfig::try_new("key", "model", Duration::from_secs(1)).unwrap())
            .unwrap();
}

fn provider_for(base_url: String, timeout: Duration) -> OpenAiProvider {
    OpenAiProvider::new(
        OpenAiConfig::try_new_with_base_url("key", "model", Some(base_url), timeout).unwrap(),
    )
    .unwrap()
}

async fn mock_response(
    status: &str,
    body: &str,
    expected_secret: Option<&str>,
) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let status = status.to_owned();
    let body = body.to_owned();
    let expected_secret = expected_secret.map(str::to_owned);
    let request = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        loop {
            let count = stream.read(&mut buffer).await.unwrap();
            request.extend_from_slice(&buffer[..count]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") || count == 0 {
                break;
            }
        }
        let request = String::from_utf8_lossy(&request).into_owned();
        if let Some(secret) = expected_secret {
            assert!(request.contains(&format!("authorization: Bearer {secret}")));
        }
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
        request
    });
    (base_url, request)
}
