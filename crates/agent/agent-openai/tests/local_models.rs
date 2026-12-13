#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assertions_on_result_states,
    reason = "test assertions and fixtures"
)]
use agent::{ErrorKind, ModelProvider, re_exports::CancellationToken};
use hn_code_agent_openai::{OpenAiConfig, OpenAiProvider, probe_local_models};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::timeout,
};

const SECRET: &str = "sk-local-model-test-key";
const BODY_LIMIT: usize = 64 * 1024;
const TEST_TIMEOUT: Duration = Duration::from_secs(3);

fn provider(base_url: String) -> OpenAiProvider {
    OpenAiProvider::new(
        OpenAiConfig::try_new_with_base_url(SECRET, "qwen-local", Some(base_url)).unwrap(),
    )
    .unwrap()
}

fn response(status: u16, body: &[u8], extra: &str) -> Vec<u8> {
    let reason = match status {
        200 => "OK",
        302 => "Found",
        401 => "Unauthorized",
        _ => "Error",
    };
    let mut bytes = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    )
    .into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

async fn request_headers(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut byte = [0_u8; 1];
    while !bytes.ends_with(b"\r\n\r\n") {
        timeout(TEST_TIMEOUT, stream.read_exact(&mut byte))
            .await
            .expect("request header deadline")
            .expect("request header read");
        bytes.push(byte[0]);
        assert!(bytes.len() < 8192, "request headers stay bounded");
    }
    String::from_utf8(bytes).expect("HTTP headers are UTF-8/ASCII")
}

async fn serve_once(
    status: u16,
    body: Vec<u8>,
    extra: impl Into<String>,
) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let extra = extra.into();
    let task = tokio::spawn(async move {
        let (mut stream, _) = timeout(TEST_TIMEOUT, listener.accept())
            .await
            .expect("request accept deadline")
            .expect("accept request");
        let headers = request_headers(&mut stream).await;
        stream
            .write_all(&response(status, &body, &extra))
            .await
            .expect("write response");
        headers
    });
    (format!("http://{address}/v1"), task)
}

async fn fetch(base_url: String) -> Result<Option<Vec<agent::LocalModel>>, agent::Error> {
    let provider = provider(base_url);
    timeout(
        TEST_TIMEOUT,
        provider.local_models(CancellationToken::new()),
    )
    .await
    .expect("discovery deadline")
}

#[tokio::test]
async fn draft_and_saved_keyless_checks_send_no_authorization() {
    let response = br#"{"data":[{"id":"local-model"}]}"#;
    let (base, task) = serve_once(200, response.to_vec(), "").await;
    let root = base.strip_suffix("/v1").unwrap();
    let models = timeout(
        TEST_TIMEOUT,
        probe_local_models(root, None, CancellationToken::new()),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert_eq!(models.len(), 1);
    let draft_request = timeout(TEST_TIMEOUT, task).await.unwrap().unwrap();
    assert!(draft_request.starts_with("GET /v1/models HTTP/1.1\r\n"));
    assert!(
        !draft_request
            .to_ascii_lowercase()
            .contains("authorization:")
    );

    let (base, task) = serve_once(200, response.to_vec(), "").await;
    let provider =
        OpenAiProvider::new(OpenAiConfig::try_new_without_api_key("local-model", base).unwrap())
            .unwrap();
    assert_eq!(
        timeout(
            TEST_TIMEOUT,
            provider.local_models(CancellationToken::new())
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap(),
        models
    );
    let saved_request = timeout(TEST_TIMEOUT, task).await.unwrap().unwrap();
    assert!(
        !saved_request
            .to_ascii_lowercase()
            .contains("authorization:")
    );
}

#[tokio::test]
async fn draft_rejects_nonstandard_paths_hostnames_and_userinfo_without_io() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    for base in [
        format!("http://{address}/custom/v1"),
        format!("http://localhost:{}/v1", address.port()),
        format!("http://user:password@{address}/v1"),
        format!("http://{address}/v1?query=1"),
    ] {
        assert!(
            probe_local_models(&base, Some(SECRET), CancellationToken::new())
                .await
                .unwrap()
                .is_none()
        );
    }
    assert!(
        timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn lists_models_from_a_loopback_ip_with_the_configured_path_and_key() {
    let body = br#"{"object":"list","data":[{"id":"qwen4-35b-a3b","max_model_len":262144},{"id":"second-model"}]}"#.to_vec();
    let (base, task) = serve_once(200, body, "").await;
    let models = fetch(format!("{base}/")).await.unwrap().unwrap();
    let request = task.await.unwrap();

    assert!(
        request.starts_with("GET /v1/models HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(
        request
            .to_ascii_lowercase()
            .contains("authorization: bearer sk-local-model-test-key\r\n")
    );
    assert_eq!(models.len(), 2);
    let first = models.first().expect("first local model");
    let second = models.get(1).expect("second local model");
    assert_eq!(first.id().as_str(), "qwen4-35b-a3b");
    assert_eq!(first.context_window_tokens(), Some(262_144));
    assert_eq!(second.id().as_str(), "second-model");
    assert_eq!(second.context_window_tokens(), None);
}

#[tokio::test]
async fn domain_hosts_are_unsupported_without_a_request() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let provider = provider(format!("http://localhost:{}/v1", address.port()));

    assert!(
        provider
            .local_models(CancellationToken::new())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn rejected_credentials_are_classified_as_authentication() {
    let (base, task) =
        serve_once(401, br#"{"error":{"message":"invalid key"}}"#.to_vec(), "").await;
    let error = fetch(base).await.unwrap_err();
    let _request = task.await.unwrap();

    assert_eq!(error.kind(), ErrorKind::Authentication);
    assert!(!error.message().contains("invalid key"));
    assert!(!error.message().contains(SECRET));
}

#[tokio::test]
async fn missing_discovery_endpoint_is_an_invalid_response() {
    let (base, task) = serve_once(404, b"not found".to_vec(), "").await;
    let error = fetch(base).await.unwrap_err();
    let _request = task.await.unwrap();

    assert_eq!(error.kind(), ErrorKind::InvalidResponse);
}

#[tokio::test]
async fn server_failures_are_classified_as_unavailable() {
    let (base, task) = serve_once(500, b"internal error".to_vec(), "").await;
    let error = fetch(base).await.unwrap_err();
    let _request = task.await.unwrap();

    assert_eq!(error.kind(), ErrorKind::Unavailable);
}

#[tokio::test]
async fn malformed_entries_control_characters_and_zero_windows_are_rejected() {
    for body in [
        br#"{"data":[]"#.as_slice(),
        br#"{"data":[{"id":"bad\nmodel"}]}"#.as_slice(),
        br#"{"data":[{"id":"qwen-local","max_model_len":0}]}"#.as_slice(),
        br#"{"data":[{"id":"duplicate"},{"id":"duplicate"}]}"#.as_slice(),
    ] {
        let (base, task) = serve_once(200, body.to_vec(), "").await;
        let error = fetch(base).await.unwrap_err();
        let _request = task.await.unwrap();
        assert_eq!(error.kind(), ErrorKind::InvalidResponse);
    }
}

#[tokio::test]
async fn lists_over_the_row_bound_are_rejected() {
    let models: Vec<_> = (0..=agent::MAX_LOCAL_MODELS)
        .map(|index| serde_json::json!({"id": format!("model-{index}")}))
        .collect();
    let body = serde_json::to_vec(&serde_json::json!({"data": models})).unwrap();
    let (base, task) = serve_once(200, body, "").await;
    let error = fetch(base).await.unwrap_err();
    let _request = task.await.unwrap();

    assert_eq!(error.kind(), ErrorKind::InvalidResponse);
}

#[tokio::test]
async fn oversized_bodies_are_rejected_before_body_read() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _request = request_headers(&mut stream).await;
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            BODY_LIMIT + 1
        );
        stream.write_all(headers.as_bytes()).await.unwrap();
    });
    let error = fetch(format!("http://{address}/v1")).await.unwrap_err();
    task.await.unwrap();

    assert_eq!(error.kind(), ErrorKind::InvalidResponse);
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_address: SocketAddr = target.local_addr().unwrap();
    let (base, task) = serve_once(
        302,
        Vec::new(),
        format!("Location: http://{target_address}/v1/models\r\n"),
    )
    .await;
    let error = fetch(base).await.unwrap_err();
    let _request = task.await.unwrap();

    assert_eq!(error.kind(), ErrorKind::InvalidResponse);
    assert!(
        timeout(Duration::from_millis(100), target.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn cancellation_closes_a_pending_local_read() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _request = request_headers(&mut stream).await;
        let _ignored = accepted_tx.send(());
        let mut byte = [0_u8; 1];
        let _ignored = stream.read(&mut byte).await;
    });
    let provider = provider(format!("http://{address}/v1"));
    let cancel = CancellationToken::new();
    let future = provider.local_models(cancel.clone());
    tokio::pin!(future);
    tokio::select! {
        result = &mut future => panic!("discovery finished before cancellation: {result:?}"),
        result = accepted_rx => result.expect("accept signal"),
    }
    cancel.cancel();
    let error = timeout(TEST_TIMEOUT, future)
        .await
        .expect("cancellation deadline")
        .unwrap_err();
    task.await.unwrap();

    assert_eq!(error.kind(), ErrorKind::Cancelled);
}
