use crate::prelude::*;

use std::{error::Error as StdError, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
    task::{JoinError, JoinHandle},
    time::timeout,
};

const FIXTURE_TIMEOUT: Duration = Duration::from_secs(1);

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
        .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap();
    let request = join_fixture(request).await;
    assert_eq!(response.content(), "hello from the model");
    assert!(request.contains("authorization: Bearer sk-test-secret"));
    assert!(request.contains(r#""model":"gpt-test""#));
    assert!(request.contains(r#""content":"hello""#));
}

#[tokio::test]
async fn history_turns_are_sent_in_order_with_mapped_roles() {
    let (base_url, request) = mock_response(
        "200 OK",
        r#"{"choices":[{"message":{"content":"ok"}}]}"#,
        None,
    )
    .await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let history = vec![
        agent::ChatTurn::try_new(ChatRole::User, "what is the capital of France?").unwrap(),
        agent::ChatTurn::try_new(ChatRole::Assistant, "Paris.").unwrap(),
    ];
    let _response = provider
        .complete(ChatRequest::try_new(RequestId::new().unwrap(), history, "and Germany?").unwrap())
        .await
        .unwrap();
    let request = join_fixture(request).await;
    let user_index = request.find(r#""role":"user","content":"what is the capital of France?""#);
    let assistant_index = request.find(r#""role":"assistant","content":"Paris.""#);
    let final_index = request.find(r#""role":"user","content":"and Germany?""#);
    assert!(user_index.is_some());
    assert!(assistant_index.is_some());
    assert!(final_index.is_some());
    assert!(user_index < assistant_index);
    assert!(assistant_index < final_index);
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
            .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), kind);
        assert!(!error.to_string().contains("sk-secret"));
        let _ = join_fixture(request).await;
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
            .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), agent::ErrorKind::InvalidResponse);
        let _ = join_fixture(request).await;
    }
}

#[tokio::test]
async fn provider_translation_preserves_source_chain_and_safe_message() {
    let (base_url, request) = mock_response("200 OK", "not json", None).await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let error = provider
        .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap_err();

    assert_eq!(error.kind(), agent::ErrorKind::InvalidResponse);
    assert_eq!(error.to_string(), "provider response is malformed");
    let source = StdError::source(&error).expect("translated provider source");
    assert_eq!(source.to_string(), "provider response is malformed");
    assert!(StdError::source(source).is_some());
    assert!(!error.to_string().contains("not json"));
    let _ = join_fixture(request).await;
}

#[tokio::test]
async fn oversized_response_body_is_rejected_before_decode() {
    let body = format!("{{\"choices\":[]}}{}", "x".repeat(256 * 1024));
    let (base_url, request) = mock_response("200 OK", &body, None).await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let error = provider
        .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), agent::ErrorKind::RequestFailed);
    assert!(!error.to_string().contains(&body));
    let _ = join_fixture(request).await;
}

#[tokio::test]
async fn timeout_and_cancellation_do_not_leave_provider_work() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let (release_sender, release_receiver) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = timeout(FIXTURE_TIMEOUT, listener.accept())
            .await
            .expect("mock server accept deadline")
            .unwrap();
        let mut request = [0_u8; 1024];
        timeout(FIXTURE_TIMEOUT, stream.read(&mut request))
            .await
            .expect("mock server read deadline")
            .unwrap();
        drop(timeout(FIXTURE_TIMEOUT, release_receiver).await);
    });
    let provider = provider_for(base_url, Duration::from_millis(30));
    let result = timeout(
        FIXTURE_TIMEOUT,
        provider.complete(
            ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap(),
        ),
    )
    .await
    .expect("provider timeout test deadline");
    release_sender.send(()).unwrap();
    join_fixture(server).await;
    let error = result.unwrap_err();
    assert_eq!(error.kind(), agent::ErrorKind::Timeout);
    assert!(StdError::source(&error).is_some());
}

#[test]
fn config_rejects_invalid_values_and_redacts_secrets() {
    OpenAiConfig::try_new("", "model", Duration::from_secs(1)).unwrap_err();
    OpenAiConfig::try_new("key\nsecret", "model", Duration::from_secs(1)).unwrap_err();
    OpenAiConfig::try_new("key", "", Duration::from_secs(1)).unwrap_err();
    OpenAiConfig::try_new("key", "model", Duration::ZERO).unwrap_err();
    OpenAiConfig::try_new("key", "model", Duration::from_nanos(1)).unwrap_err();
    OpenAiConfig::try_new("key", "model", Duration::from_secs(121)).unwrap_err();
    OpenAiConfig::try_new_with_base_url(
        "key",
        "model",
        Some("file:///tmp"),
        Duration::from_secs(1),
    )
    .unwrap_err();
    OpenAiConfig::try_new("key", "x".repeat(257), Duration::from_secs(1)).unwrap_err();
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
        let (mut stream, _) = timeout(FIXTURE_TIMEOUT, listener.accept())
            .await
            .expect("mock server accept deadline")
            .unwrap();
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        loop {
            let count = timeout(FIXTURE_TIMEOUT, stream.read(&mut buffer))
                .await
                .expect("mock server read deadline")
                .unwrap();
            request.extend_from_slice(buffer.get(..count).expect("read count fits request buffer"));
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
        timeout(FIXTURE_TIMEOUT, stream.write_all(response.as_bytes()))
            .await
            .expect("mock server write deadline")
            .unwrap();
        request
    });
    (base_url, request)
}

async fn join_fixture<T>(mut task: JoinHandle<T>) -> T {
    match timeout(FIXTURE_TIMEOUT, &mut task).await {
        Ok(result) => result.expect("mock server task"),
        Err(_) => {
            let result = abort_and_drain_fixture(task).await;
            match result {
                Ok(_) => {}
                Err(error) if error.is_cancelled() => {}
                Err(error) => panic!("mock server task failed during drain: {error:?}"),
            }
            panic!("mock server join deadline");
        }
    }
}

async fn abort_and_drain_fixture<T>(task: JoinHandle<T>) -> Result<T, JoinError> {
    task.abort();
    task.await
}

#[tokio::test]
async fn fixture_timeout_aborts_and_drains_pending_task() {
    let mut task = tokio::spawn(std::future::pending::<()>());
    let _timeout = timeout(Duration::from_millis(1), &mut task)
        .await
        .unwrap_err();
    let result = abort_and_drain_fixture(task).await;
    assert!(matches!(result, Err(error) if error.is_cancelled()));
}
