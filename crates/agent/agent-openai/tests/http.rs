//! The provider over real HTTP: wire shape, error classes, cancellation, secrecy.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::get_unwrap,
    clippy::panic,
    clippy::assertions_on_result_states,
    reason = "test assertions and fixtures"
)]
use agent::{
    BlockKind, ChatBlock, ChatMessage, ChatRequest, ChatRequestParts, Effect, ErrorKind,
    FinishReason, ModelCallRef, ModelEvent, ModelProvider, OutputKind, ProviderCallId,
    ProviderDetail, ReplayFormat, ReplayState, TokenUsage, ToolArgs, ToolCallRequest,
    ToolDeadlines, ToolDescriptor, ToolName,
    re_exports::{BoxStream, CancellationToken},
};
use futures_util::StreamExt;
use hn_code_agent_openai::{OpenAiConfig, OpenAiProvider, ReasoningEffort, model_provider};
use httpmock::{Method::POST, MockServer};
use id_base::TurnId;
use serde_json::{Value, json};
use std::{
    error::Error as StdError,
    io,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    time::timeout,
};

const SECRET: &str = "sk-very-secret-key";
const FIXTURE_TIMEOUT: Duration = Duration::from_secs(5);
const PATH: &str = "/v1/chat/completions";
const SUCCESS_BODY: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<OpenAiProvider>();
    assert_send_sync::<OpenAiConfig>();
    assert_send_sync::<dyn ModelProvider>();
};

fn provider(base_url: String) -> OpenAiProvider {
    let config = OpenAiConfig::try_new_with_base_url(SECRET, "gpt-test", Some(base_url)).unwrap();
    OpenAiProvider::new(config).unwrap()
}

fn request_with(system: Option<&str>, messages: Vec<ChatMessage>) -> ChatRequest {
    ChatRequest::try_new(ChatRequestParts {
        call: ModelCallRef::new(TurnId::random().unwrap(), 1),
        system: system.map(str::to_owned),
        messages,
        tools: Vec::new(),
    })
    .unwrap()
}

fn request() -> ChatRequest {
    request_with(
        None,
        vec![ChatMessage::User {
            text: "hello".to_owned(),
        }],
    )
}

fn descriptor(schema: &str) -> ToolDescriptor {
    ToolDescriptor::try_new(
        ToolName::try_new("read_file").unwrap(),
        "reads a file",
        schema,
        Effect::ReadWorkspace.into(),
        ToolDeadlines::try_new(Duration::from_secs(1), Duration::from_secs(2)).unwrap(),
        OutputKind::Text,
    )
    .unwrap()
}

async fn collect(
    stream: BoxStream<'_, Result<ModelEvent, agent::Error>>,
) -> Vec<Result<ModelEvent, agent::Error>> {
    timeout(FIXTURE_TIMEOUT, stream.collect())
        .await
        .expect("stream deadline")
}

async fn run(
    provider: &OpenAiProvider,
    request: ChatRequest,
) -> Vec<Result<ModelEvent, agent::Error>> {
    collect(provider.stream(request, CancellationToken::new())).await
}

async fn serve(status: u16, retry_after: Option<&str>, body: &str) -> MockServer {
    let server = MockServer::start_async().await;
    server
        .mock_async(|when, then| {
            when.method(POST).path(PATH);
            let then = then.status(status).body(body);
            if let Some(value) = retry_after {
                then.header("retry-after", value);
            }
        })
        .await;
    server
}

async fn failure(status: u16, retry_after: Option<&str>, body: &str) -> agent::Error {
    let server = serve(status, retry_after, body).await;
    let mut items = run(&provider(server.base_url()), request()).await;
    assert_eq!(items.len(), 1, "an error is the only and last item");
    items.remove(0).unwrap_err()
}

#[tokio::test]
async fn request_body_has_the_streaming_wire_shape() {
    let server = MockServer::start_async().await;
    let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let capture = captured.clone();
    let authorization: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let auth = authorization.clone();
    server
        .mock_async(move |when, then| {
            when.method(POST).path(PATH).is_true(move |request| {
                *capture.lock().unwrap() = serde_json::from_slice(request.body_ref()).ok();
                auth.lock().unwrap().extend(
                    request
                        .headers()
                        .get_all("authorization")
                        .iter()
                        .map(|value| value.to_str().unwrap().to_owned()),
                );
                true
            });
            then.status(200).body(SUCCESS_BODY);
        })
        .await;
    let config = OpenAiConfig::try_new_with_base_url(SECRET, "gpt-test", Some(server.base_url()))
        .unwrap()
        .with_max_tokens(512)
        .unwrap()
        .with_temperature(0.5)
        .unwrap()
        .with_reasoning_effort(ReasoningEffort::High);
    let provider = OpenAiProvider::new(config).unwrap();
    let call_id = ProviderCallId::try_new("call_1").unwrap();
    let messages = vec![
        ChatMessage::User {
            text: "hello".to_owned(),
        },
        ChatMessage::Assistant {
            blocks: vec![
                ChatBlock {
                    kind: BlockKind::Thinking,
                    text: "private reasoning".to_owned(),
                },
                ChatBlock {
                    kind: BlockKind::Text,
                    text: "reading".to_owned(),
                },
            ],
            tool_calls: vec![ToolCallRequest::new(
                call_id.clone(),
                ToolName::try_new("read_file").unwrap(),
                ToolArgs::try_new(r#"{"path": "a" }"#).unwrap(),
            )],
            // Another provider's state; this adapter drops it.
            replay: Some(
                ReplayState::try_new(
                    ReplayFormat::OpenRouterReasoningDetailsV1,
                    r#"[{"type":"reasoning.text","text":"x"}]"#,
                )
                .unwrap(),
            ),
        },
        ChatMessage::ToolResult {
            call_id,
            content: "contents".to_owned(),
        },
        ChatMessage::Assistant {
            blocks: vec![ChatBlock {
                kind: BlockKind::Thinking,
                text: "only thinking".to_owned(),
            }],
            tool_calls: Vec::new(),
            replay: None,
        },
    ];
    let request = ChatRequest::try_new(ChatRequestParts {
        call: ModelCallRef::new(TurnId::random().unwrap(), 1),
        system: Some("be terse".to_owned()),
        messages,
        tools: vec![descriptor(r#"{"type":"object"}"#)],
    })
    .unwrap();
    let items = run(&provider, request).await;
    assert!(items.iter().all(Result::is_ok));
    let body = captured.lock().unwrap().take().unwrap();
    assert_eq!(
        body,
        json!({
            "model": "gpt-test",
            "max_tokens": 512,
            "temperature": 0.5,
            "reasoning_effort": "high",
            "stream": true,
            "stream_options": {"include_usage": true},
            "messages": [
                {"role": "system", "content": "be terse"},
                {"role": "user", "content": "hello"},
                {
                    "role": "assistant",
                    "content": "reading",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {"name": "read_file", "arguments": "{\"path\": \"a\" }"},
                    }],
                },
                {"role": "tool", "content": "contents", "tool_call_id": "call_1"},
            ],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "read_file",
                    "description": "reads a file",
                    "parameters": {"type": "object"},
                },
            }],
        })
    );
    assert_eq!(
        authorization.lock().unwrap().first().map(String::as_str),
        Some(format!("Bearer {SECRET}").as_str())
    );
}

#[tokio::test]
async fn unset_model_parameters_are_omitted() {
    let server = MockServer::start_async().await;
    let captured: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let capture = captured.clone();
    server
        .mock_async(move |when, then| {
            when.method(POST).path(PATH).is_true(move |request| {
                *capture.lock().unwrap() = serde_json::from_slice(request.body_ref()).ok();
                true
            });
            then.status(200).body(SUCCESS_BODY);
        })
        .await;
    let _items = run(&provider(server.base_url()), request()).await;
    let body = captured.lock().unwrap().take().unwrap();
    for field in ["max_tokens", "temperature", "reasoning_effort", "tools"] {
        assert!(body.get(field).is_none(), "{field}");
    }
}

#[tokio::test]
async fn every_reasoning_effort_has_its_wire_name() {
    for (effort, wire) in [
        (ReasoningEffort::None, "none"),
        (ReasoningEffort::Minimal, "minimal"),
        (ReasoningEffort::Low, "low"),
        (ReasoningEffort::Medium, "medium"),
        (ReasoningEffort::High, "high"),
        (ReasoningEffort::XHigh, "xhigh"),
        (ReasoningEffort::Max, "max"),
    ] {
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(move |when, then| {
                when.method(POST)
                    .path(PATH)
                    .json_body_includes(json!({ "reasoning_effort": wire }).to_string());
                then.status(200).body(SUCCESS_BODY);
            })
            .await;
        let config =
            OpenAiConfig::try_new_with_base_url(SECRET, "gpt-test", Some(server.base_url()))
                .unwrap()
                .with_reasoning_effort(effort);
        let items = run(&OpenAiProvider::new(config).unwrap(), request()).await;
        assert!(items.iter().all(Result::is_ok), "{wire}");
        mock.assert_async().await;
    }
}

#[tokio::test]
async fn successful_stream_yields_usage_before_finish_over_http() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":4}}\n\n",
        "data: [DONE]\n\n",
    );
    let server = serve(200, None, body).await;
    let events: Vec<ModelEvent> = run(&provider(server.base_url()), request())
        .await
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        events.get(2),
        Some(&ModelEvent::Usage(TokenUsage {
            input: 3,
            output: 4,
            ..TokenUsage::default()
        }))
    );
    assert_eq!(
        events.get(3),
        Some(&ModelEvent::Finish {
            reason: FinishReason::EndTurn
        })
    );
    assert_eq!(events.len(), 4);
}

#[tokio::test]
async fn status_402_is_billing() {
    assert_eq!(failure(402, None, "{}").await.kind(), ErrorKind::Billing);
}

#[tokio::test]
async fn status_401_403_are_authentication() {
    for status in [401, 403] {
        assert_eq!(
            failure(status, None, "{}").await.kind(),
            ErrorKind::Authentication,
            "{status}"
        );
    }
}

#[tokio::test]
async fn status_429_is_rate_limited_with_the_retry_hint() {
    assert_eq!(
        failure(429, Some("7"), "{}").await.kind(),
        ErrorKind::RateLimited {
            retry_after: Some(Duration::from_secs(7))
        }
    );
    assert_eq!(
        failure(429, None, "{}").await.kind(),
        ErrorKind::RateLimited { retry_after: None }
    );
}

#[tokio::test]
async fn other_client_errors_are_invalid_request() {
    for status in [400, 422] {
        assert_eq!(
            failure(status, None, r#"{"error":{"message":"nope"}}"#)
                .await
                .kind(),
            ErrorKind::InvalidRequest,
            "{status}"
        );
    }
}

#[tokio::test]
async fn a_missing_model_is_model_unavailable_with_the_provider_detail() {
    let body =
        r#"{"error":{"code":"model_not_found","message":"The model `gpt-x` does not exist"}}"#;
    for (status, body) in [(404, body), (400, body), (404, "not found")] {
        let error = failure(status, None, body).await;
        assert_eq!(error.kind(), ErrorKind::ModelUnavailable, "{status} {body}");
        assert!(!error.to_string().contains("does not exist"));
    }
    let error = failure(404, None, body).await;
    let detail = ProviderDetail::find(&error).unwrap();
    assert_eq!(detail.as_str(), "The model `gpt-x` does not exist");
}

#[tokio::test]
async fn a_non_json_error_body_is_kept_as_a_sanitised_detail() {
    let error = failure(400, None, "<html>\n\tbad\u{7}  gateway</html>").await;
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    let detail = ProviderDetail::find(&error).unwrap();
    assert_eq!(detail.as_str(), "<html> bad gateway</html>");
}

#[tokio::test]
async fn context_overflow_is_context_too_large() {
    for (status, body) in [
        (400, r#"{"error":{"code":"context_length_exceeded"}}"#),
        (
            400,
            r#"{"error":{"message":"This model's maximum context length is 8192 tokens"}}"#,
        ),
        (413, "too big"),
    ] {
        assert_eq!(
            failure(status, None, body).await.kind(),
            ErrorKind::ContextTooLarge,
            "{body}"
        );
    }
}

#[tokio::test]
async fn status_408_504_are_timeout() {
    for status in [408, 504] {
        assert_eq!(
            failure(status, None, "").await.kind(),
            ErrorKind::Timeout,
            "{status}"
        );
    }
}

#[tokio::test]
async fn server_errors_are_unavailable() {
    for status in [500, 502, 503, 529] {
        assert_eq!(
            failure(status, None, "<html>").await.kind(),
            ErrorKind::Unavailable,
            "{status}"
        );
    }
}

#[tokio::test]
async fn a_redirect_is_not_followed_and_is_an_invalid_response() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST).path(PATH);
            then.status(307)
                .header("location", "https://elsewhere.invalid/");
        })
        .await;
    let items = run(&provider(server.base_url()), request()).await;
    assert_eq!(
        items.first().unwrap().as_ref().unwrap_err().kind(),
        ErrorKind::InvalidResponse
    );
    assert_eq!(mock.calls_async().await, 1);
}

/// An address that refuses connections, its port taken while the streams live.
async fn refusing_address() -> (std::net::SocketAddr, [TcpStream; 2]) {
    let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socket = TcpSocket::new_v4().unwrap();
    // Bound before connecting, so no other connect can share the port.
    socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let connect = socket.connect(peer.local_addr().unwrap());
    let held = timeout(FIXTURE_TIMEOUT, connect).await.unwrap().unwrap();
    let accepted = timeout(FIXTURE_TIMEOUT, peer.accept())
        .await
        .unwrap()
        .unwrap();
    (held.local_addr().unwrap(), [held, accepted.0])
}

#[tokio::test]
async fn connection_failure_is_transport_and_keeps_its_source() {
    let (address, _held) = refusing_address().await;
    let base_url = format!("http://{address}");
    let mut items = run(&provider(base_url), request()).await;
    let error = items.remove(0).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Transport);
    assert!(error.source().is_some());
}

#[tokio::test]
async fn failed_requests_are_not_retried() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST).path(PATH);
            then.status(503);
        })
        .await;
    let _items = run(&provider(server.base_url()), request()).await;
    assert_eq!(mock.calls_async().await, 1);
}

#[tokio::test]
async fn malformed_event_over_http_is_the_last_item() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\ndata: nope\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\n";
    let server = serve(200, None, body).await;
    let items = run(&provider(server.base_url()), request()).await;
    assert_eq!(items.len(), 3);
    assert_eq!(
        items.last().unwrap().as_ref().unwrap_err().kind(),
        ErrorKind::InvalidResponse
    );
}

#[tokio::test]
async fn invalid_tool_schema_fails_before_any_request() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST).path(PATH);
            then.status(200).body(SUCCESS_BODY);
        })
        .await;
    let request = ChatRequest::try_new(ChatRequestParts {
        call: ModelCallRef::new(TurnId::random().unwrap(), 1),
        system: None,
        messages: vec![ChatMessage::User {
            text: "hello".to_owned(),
        }],
        tools: vec![descriptor("{not json")],
    })
    .unwrap();
    let mut items = run(&provider(server.base_url()), request).await;
    assert_eq!(
        items.remove(0).unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
    assert_eq!(mock.calls_async().await, 0);
}

#[tokio::test]
async fn the_stream_makes_no_request_before_its_first_poll() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST).path(PATH);
            then.status(200).body(SUCCESS_BODY);
        })
        .await;
    let provider = provider(server.base_url());
    drop(provider.stream(request(), CancellationToken::new()));
    assert_eq!(mock.calls_async().await, 0);
}

/// Accepts one connection and answers with headers plus `first_event`, unfinished.
async fn hanging_server(first_event: &'static str) -> (String, tokio::task::JoinHandle<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = timeout(FIXTURE_TIMEOUT, listener.accept())
            .await
            .expect("accept deadline")
            .unwrap();
        let mut seen = Vec::new();
        let mut buffer = [0_u8; 4096];
        while !request_is_complete(&seen) {
            let read = timeout(FIXTURE_TIMEOUT, socket.read(&mut buffer))
                .await
                .expect("request read deadline")
                .unwrap();
            assert_ne!(read, 0, "client closed before sending its request");
            seen.extend_from_slice(buffer.get(..read).unwrap());
        }
        let chunk = format!("{:x}\r\n{first_event}\r\n", first_event.len());
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        socket.write_all(head.as_bytes()).await.unwrap();
        socket.write_all(chunk.as_bytes()).await.unwrap();
        socket.flush().await.unwrap();
        socket
    });
    (base_url, server)
}

fn request_is_complete(seen: &[u8]) -> bool {
    let text = String::from_utf8_lossy(seen);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    body.len() >= length
}

/// Waits for the peer to close: reads return 0 or a reset, never more data.
async fn assert_peer_closes(mut socket: TcpStream) {
    let mut buffer = [0_u8; 64];
    let read = timeout(FIXTURE_TIMEOUT, socket.read(&mut buffer))
        .await
        .expect("client must close the connection");
    match read {
        Ok(count) => assert_eq!(count, 0, "client sent unexpected bytes"),
        Err(error) => assert_eq!(error.kind(), io::ErrorKind::ConnectionReset),
    }
}

#[tokio::test]
async fn dropping_the_stream_aborts_the_http_request() {
    let (base_url, server) =
        hanging_server("data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n").await;
    let provider = provider(base_url);
    let mut stream = provider.stream(request(), CancellationToken::new());
    let first = timeout(FIXTURE_TIMEOUT, stream.next())
        .await
        .expect("first event deadline");
    assert!(matches!(first, Some(Ok(ModelEvent::BlockStart { .. }))));
    let socket = timeout(FIXTURE_TIMEOUT, server)
        .await
        .expect("server deadline")
        .unwrap();
    drop(stream);
    assert_peer_closes(socket).await;
}

#[tokio::test]
async fn cancelling_mid_stream_yields_cancelled_and_aborts_the_http_request() {
    let (base_url, server) =
        hanging_server("data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n").await;
    let provider = provider(base_url);
    let cancel = CancellationToken::new();
    let mut stream = provider.stream(request(), cancel.clone());
    for _ in 0..2 {
        let item = timeout(FIXTURE_TIMEOUT, stream.next())
            .await
            .expect("event deadline");
        assert!(matches!(item, Some(Ok(_))));
    }
    let socket = timeout(FIXTURE_TIMEOUT, server)
        .await
        .expect("server deadline")
        .unwrap();
    let pending = stream.next();
    let canceller = async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
    };
    let (item, ()) = timeout(FIXTURE_TIMEOUT, async { tokio::join!(pending, canceller) })
        .await
        .expect("cancel deadline");
    assert_eq!(item.unwrap().unwrap_err().kind(), ErrorKind::Cancelled);
    assert!(stream.next().await.is_none());
    assert_peer_closes(socket).await;
}

#[tokio::test]
async fn cancelling_before_the_first_poll_sends_nothing() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST).path(PATH);
            then.status(200).body(SUCCESS_BODY);
        })
        .await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let mut items = collect(provider(server.base_url()).stream(request(), cancel)).await;
    assert_eq!(items.remove(0).unwrap_err().kind(), ErrorKind::Cancelled);
    assert_eq!(mock.calls_async().await, 0);
}

#[test]
fn config_and_provider_debug_redact_the_key() {
    let config = OpenAiConfig::try_new(SECRET, "gpt-test").unwrap();
    let debug = format!("{config:?}");
    assert!(!debug.contains(SECRET));
    assert!(debug.contains("gpt-test"));
    let provider = OpenAiProvider::new(config).unwrap();
    assert!(!format!("{provider:?}").contains(SECRET));
}

#[tokio::test]
async fn errors_never_contain_the_key_or_provider_text() {
    let body = format!(r#"{{"error":{{"message":"bad key {SECRET} provider-text"}}}}"#);
    let error = failure(401, None, &body).await;
    let rendered = format!("{error} {error:?}");
    assert!(!rendered.contains(SECRET));
    assert!(!rendered.contains("provider-text"));
    let detail = ProviderDetail::find(&error).unwrap().as_str();
    assert!(detail.contains("provider-text"));
    assert!(!detail.contains(SECRET), "{detail}");
}

#[tokio::test]
async fn connection_errors_never_contain_the_key() {
    let (address, _held) = refusing_address().await;
    let base_url = format!("http://{address}");
    let mut items = run(&provider(base_url), request()).await;
    let error = items.remove(0).unwrap_err();
    assert!(!format!("{error} {error:?}").contains(SECRET));
}

fn assert_send<T: Send>(_value: &T) {}

#[tokio::test]
async fn model_provider_returns_a_usable_trait_object() {
    let server = serve(200, None, SUCCESS_BODY).await;
    let config =
        OpenAiConfig::try_new_with_base_url(SECRET, "gpt-test", Some(server.base_url())).unwrap();
    let provider: Arc<dyn ModelProvider> = model_provider(config).unwrap();
    assert!(provider.capabilities().tool_calls);
    let stream = provider.stream(request(), CancellationToken::new());
    assert_send(&stream);
    assert!(collect(stream).await.iter().all(Result::is_ok));
}

#[test]
fn config_rejects_invalid_values() {
    for key in ["", "has space", "new\nline"] {
        assert!(OpenAiConfig::try_new(key, "model").is_err());
    }
    assert!(OpenAiConfig::try_new("key", "").is_err());
    let long = "x".repeat(10_000);
    assert!(OpenAiConfig::try_new(long.clone(), "model").is_err());
    assert!(OpenAiConfig::try_new("key", long).is_err());
    for url in [
        "ftp://host",
        "not a url",
        "https://user:pass@host",
        "https://host?query=1",
        "https://host#fragment",
    ] {
        assert!(
            OpenAiConfig::try_new_with_base_url("key", "model", Some(url)).is_err(),
            "{url}"
        );
    }
    let config = OpenAiConfig::try_new("key", "model").unwrap();
    assert!(config.with_max_tokens(0).is_err());
    for temperature in [-0.1, 2.1, f32::NAN] {
        let config = OpenAiConfig::try_new("key", "model").unwrap();
        assert!(config.with_temperature(temperature).is_err());
    }
}

/// A long script arrives in many small events, so the wire may carry far more than the reply.
#[tokio::test]
async fn wire_overhead_is_allowed_where_as_much_reply_text_is_not() {
    const PART: usize = 7 * 1024 * 1024;
    let end = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let filler = "x".repeat(PART);
    let overhead = format!(": {filler}\n\n").repeat(10) + end;
    let server = serve(200, None, &overhead).await;
    let items = run(&provider(server.base_url()), request()).await;
    assert!(matches!(items.last(), Some(Ok(ModelEvent::Finish { .. }))));

    let text = format!(
        "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{filler}\"}}}}]}}\n\n"
    );
    let server = serve(200, None, &(text.repeat(10) + end)).await;
    let items = run(&provider(server.base_url()), request()).await;
    let error = items.last().unwrap().as_ref().unwrap_err();
    assert_eq!(error.kind(), agent::ErrorKind::InvalidResponse);
    assert_eq!(error.message(), "reply is too large");
}

#[tokio::test]
async fn a_self_hosted_server_is_told_the_room_unless_a_limit_is_set() {
    for (limit, room, sent) in [
        (None, Some(200_000), json!(200_000)),
        (Some(512), Some(200_000), json!(512)),
        (Some(300_000), Some(200_000), json!(300_000)),
    ] {
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(move |when, then| {
                when.method(POST)
                    .path(PATH)
                    .json_body_includes(json!({ "max_tokens": sent }).to_string());
                then.status(200).body(SUCCESS_BODY);
            })
            .await;
        let url = Some(server.base_url());
        let mut config = OpenAiConfig::try_new_with_base_url(SECRET, "gpt-test", url).unwrap();
        if let Some(limit) = limit {
            config = config.with_max_tokens(limit).unwrap();
        }
        let request = request().with_output_room(room.and_then(agent::OutputRoom::new));
        let items = run(&OpenAiProvider::new(config).unwrap(), request).await;
        assert!(items.iter().all(Result::is_ok));
        mock.assert_async().await;
    }
}
