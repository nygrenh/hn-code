//! The provider over loopback HTTP: wire shape, error classes, cancellation, secrecy.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::assertions_on_result_states,
    reason = "test assertions and fixtures"
)]
use agent::{
    ChatMessage, ChatRequest, ChatRequestParts, ErrorKind, FinishReason, ModelCallRef, ModelEvent,
    ModelProvider, ProviderDetail, ReplayFormat,
    re_exports::{BoxStream, CancellationToken},
};
use futures_util::StreamExt;
use hn_code_agent_openrouter::{
    OpenRouterConfig, OpenRouterProvider, Reasoning, ReasoningEffort, model_provider,
};
use httpmock::{Method::POST, MockServer};
use id_base::TurnId;
use serde_json::{Value, json};
use std::{error::Error as StdError, io, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    time::timeout,
};

const SECRET: &str = "sk-or-v1-very-secret-key";
const MODEL: &str = "anthropic/claude-sonnet-4.5";
const FIXTURE_TIMEOUT: Duration = Duration::from_secs(5);
const PATH: &str = "/api/v1/chat/completions";

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<OpenRouterProvider>();
    assert_send_sync::<OpenRouterConfig>();
};

fn base_url(server: &str) -> String {
    format!("{server}/api/v1")
}

fn provider(server: &str) -> OpenRouterProvider {
    let config = OpenRouterConfig::try_new(SECRET, MODEL)
        .unwrap()
        .with_base_url(base_url(server))
        .unwrap()
        .with_fallback_models(["openai/gpt-5"])
        .unwrap()
        .with_reasoning(Reasoning::Effort(ReasoningEffort::High));
    OpenRouterProvider::new(config).unwrap()
}

fn request() -> ChatRequest {
    ChatRequest::try_new(ChatRequestParts {
        call: ModelCallRef::new(TurnId::random().unwrap(), 1),
        system: Some("be brief".to_owned()),
        messages: vec![ChatMessage::User {
            text: "hello".to_owned(),
        }],
        tools: Vec::new(),
    })
    .unwrap()
}

fn data(value: &Value) -> String {
    format!("data: {value}\n\n")
}

fn success_body() -> String {
    [
        ": OPENROUTER PROCESSING\n\n".to_owned(),
        data(
            &json!({"model": "openai/gpt-5", "provider": "OpenAI", "choices": [{"delta": {
            "reasoning": "hm", "reasoning_details": [{"type": "reasoning.encrypted",
            "data": "enc", "id": "rs_1", "format": "openai-responses-v1", "index": 0}]}}]}),
        ),
        data(&json!({"choices": [{"delta": {"content": "hi"}, "finish_reason": "stop"}]})),
        data(
            &json!({"choices": [{"delta": {"content": ""}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 5, "completion_tokens": 2, "cost": 0.0001}}),
        ),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat()
}

async fn collect(
    stream: BoxStream<'_, Result<ModelEvent, agent::Error>>,
) -> Vec<Result<ModelEvent, agent::Error>> {
    timeout(FIXTURE_TIMEOUT, stream.collect())
        .await
        .expect("stream deadline")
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
    let provider = provider(&server.base_url());
    let mut items = collect(provider.stream(request(), CancellationToken::new())).await;
    assert_eq!(items.len(), 1, "an error is the only and last item");
    items.remove(0).unwrap_err()
}

#[tokio::test]
async fn request_carries_auth_title_and_openrouter_fields() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.method(POST)
                .path(PATH)
                .header("authorization", format!("Bearer {SECRET}"))
                .header("x-openrouter-title", "hn-code")
                .header("accept", "text/event-stream")
                .json_body_includes(r#"{"models":["openai/gpt-5"]}"#)
                .json_body_includes(r#"{"reasoning":{"effort":"high"}}"#)
                .json_body_includes(r#"{"stream":true}"#)
                .json_body_includes(
                    r#"{"messages":[{"role":"system","content":"be brief"},{"role":"user","content":"hello"}]}"#,
                );
            then.status(200).body(success_body());
        })
        .await;
    let provider = provider(&server.base_url());
    let items = collect(provider.stream(request(), CancellationToken::new())).await;
    mock.assert_async().await;
    let events: Vec<ModelEvent> = items.into_iter().map(Result::unwrap).collect();
    let served = events.iter().find_map(|event| match event {
        ModelEvent::Served { model, provider } => Some((model.clone(), provider.clone())),
        _ => None,
    });
    let (model, served_provider) = served.unwrap();
    assert_eq!(model.as_str(), "openai/gpt-5");
    assert_eq!(served_provider.unwrap().as_str(), "OpenAI");
    assert!(events.iter().any(|event| matches!(
        event,
        ModelEvent::ReplayState(state) if state.format() == ReplayFormat::OpenRouterReasoningDetailsV1
    )));
    let ModelEvent::Usage(usage) = &events[events.len() - 2] else {
        panic!("usage precedes finish: {events:?}");
    };
    assert_eq!(usage.cost.unwrap().as_pico(), 100_000_000);
    assert_eq!(
        events.last(),
        Some(&ModelEvent::Finish {
            reason: FinishReason::EndTurn
        })
    );
}

#[tokio::test]
async fn statuses_are_classified_over_http() {
    let moderation = r#"{"error":{"code":403,"message":"flagged","metadata":{"reasons":["x"]}}}"#;
    let cases = [
        (401, None, "{}", ErrorKind::Authentication),
        (
            402,
            None,
            r#"{"error":{"code":402,"message":"no credits"}}"#,
            ErrorKind::Billing,
        ),
        (403, None, moderation, ErrorKind::InvalidRequest),
        (403, None, "{}", ErrorKind::Authentication),
        (408, None, "{}", ErrorKind::Timeout),
        (
            429,
            Some("3"),
            "{}",
            ErrorKind::RateLimited {
                retry_after: Some(Duration::from_secs(3)),
            },
        ),
        (400, None, "{}", ErrorKind::InvalidRequest),
        (502, None, "{}", ErrorKind::Unavailable),
        (503, None, "{}", ErrorKind::Unavailable),
    ];
    for (status, retry_after, body, expected) in cases {
        let error = failure(status, retry_after, body).await;
        assert_eq!(error.kind(), expected, "{status}");
    }
}

// The response OpenRouter sends when the account's privacy settings exclude every endpoint.
const GUARDRAIL_404: &str = r#"{"error":{"message":"0 endpoints out of 1 requested are available matching your guardrail restrictions and data policy. We removed them for the following reasons ...:\nFree model training violation (account settings): 1 endpoint excluded; configurable at https://openrouter.ai/settings/privacy","code":404,"metadata":{"input_endpoint_count":1,"ineligibility_reasons":[{"reason":"free-model-training-violation-by-account","endpoint_count":1,"configure_url":"https://openrouter.ai/settings/privacy"}],"routing_funnel":[],"failed_routing_step":"Filter by Guardrails"}}}"#;

#[tokio::test]
async fn a_privacy_settings_refusal_is_model_unavailable_with_the_provider_detail() {
    let error = failure(404, None, GUARDRAIL_404).await;
    assert_eq!(error.kind(), ErrorKind::ModelUnavailable);
    assert!(
        error.message().contains("openrouter.ai/settings/privacy"),
        "{}",
        error.message()
    );
    assert!(!error.message().contains("0 endpoints"));
    let detail = ProviderDetail::find(&error).unwrap().as_str();
    assert!(
        detail.starts_with("0 endpoints out of 1 requested"),
        "{detail}"
    );
    assert!(detail.contains("Free model training violation"), "{detail}");
    assert!(!detail.contains('\n'));
}

#[tokio::test]
async fn a_plain_404_is_model_unavailable() {
    for body in [
        r#"{"error":{"code":404,"message":"No such model"}}"#,
        "not found",
        "",
    ] {
        let error = failure(404, None, body).await;
        assert_eq!(error.kind(), ErrorKind::ModelUnavailable, "{body}");
        assert!(!error.message().contains("privacy"));
    }
}

#[tokio::test]
async fn an_error_only_success_stream_is_classified() {
    let body = data(&json!({"error": {"code": 402, "message": "credits"},
        "choices": [{"delta": {"content": ""}, "finish_reason": "error"}]}));
    assert_eq!(failure(200, None, &body).await.kind(), ErrorKind::Billing);
}

#[tokio::test]
async fn a_mid_stream_error_ends_the_stream_after_delivered_events() {
    let body = [
        data(&json!({"choices": [{"delta": {"content": "par"}}]})),
        data(&json!({"error": {"code": 502, "message": "upstream"},
            "choices": [{"delta": {"content": ""}, "finish_reason": "error"}]})),
    ]
    .concat();
    let server = serve(200, None, &body).await;
    let provider = provider(&server.base_url());
    let items = collect(provider.stream(request(), CancellationToken::new())).await;
    assert_eq!(items.len(), 3);
    assert!(items[0].is_ok() && items[1].is_ok());
    assert_eq!(
        items[2].as_ref().unwrap_err().kind(),
        ErrorKind::Unavailable
    );
}

#[tokio::test]
async fn an_oversize_stream_event_is_an_invalid_response() {
    let body = format!("data: {}", "x".repeat(9 * 1024 * 1024));
    assert_eq!(
        failure(200, None, &body).await.kind(),
        ErrorKind::InvalidResponse
    );
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let server = MockServer::start_async().await;
    let target = server
        .mock_async(|when, then| {
            when.path("/elsewhere");
            then.status(200).body(success_body());
        })
        .await;
    server
        .mock_async(|when, then| {
            when.method(POST).path(PATH);
            then.status(307).header("location", "/elsewhere");
        })
        .await;
    let provider = provider(&server.base_url());
    let items = collect(provider.stream(request(), CancellationToken::new())).await;
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0].as_ref().unwrap_err().kind(),
        ErrorKind::InvalidResponse
    );
    assert_eq!(target.calls_async().await, 0);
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
async fn connection_failure_is_transport_with_a_source() {
    let (address, _held) = refusing_address().await;
    let provider = provider(&format!("http://{address}"));
    let items = collect(provider.stream(request(), CancellationToken::new())).await;
    let error = items.into_iter().next().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Transport);
    assert!(error.source().is_some());
    assert!(!format!("{error:?}").contains(SECRET));
}

#[tokio::test]
async fn the_stream_makes_no_request_before_its_first_poll_and_a_fired_token_sends_nothing() {
    let server = MockServer::start_async().await;
    let mock = server
        .mock_async(|when, then| {
            when.any_request();
            then.status(200).body(success_body());
        })
        .await;
    let provider = provider(&server.base_url());
    drop(provider.stream(request(), CancellationToken::new()));
    let cancel = CancellationToken::new();
    cancel.cancel();
    let items = collect(provider.stream(request(), cancel)).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].as_ref().unwrap_err().kind(), ErrorKind::Cancelled);
    assert_eq!(mock.calls_async().await, 0);
}

/// Accepts one connection; with `first_event` it answers headers plus that
/// event and stalls, otherwise it stalls before sending headers.
async fn hanging_server(
    first_event: Option<&'static str>,
) -> (String, tokio::task::JoinHandle<TcpStream>) {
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
            seen.extend_from_slice(&buffer[..read]);
        }
        if let Some(event) = first_event {
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
            let chunk = format!("{:x}\r\n{event}\r\n", event.len());
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(chunk.as_bytes()).await.unwrap();
            socket.flush().await.unwrap();
        }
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
async fn cancelling_before_headers_yields_cancelled_and_closes_the_connection() {
    let (server_url, server) = hanging_server(None).await;
    let provider = provider(&server_url);
    let cancel = CancellationToken::new();
    let mut stream = provider.stream(request(), cancel.clone());
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        cancel.cancel();
    });
    let item = timeout(FIXTURE_TIMEOUT, stream.next())
        .await
        .expect("cancel deadline")
        .unwrap();
    assert_eq!(item.unwrap_err().kind(), ErrorKind::Cancelled);
    assert!(stream.next().await.is_none());
    drop(stream);
    canceller.await.unwrap();
    let socket = timeout(FIXTURE_TIMEOUT, server)
        .await
        .expect("server join deadline")
        .unwrap();
    assert_peer_closes(socket).await;
}

#[tokio::test]
async fn cancelling_after_headers_yields_cancelled_and_closes_the_connection() {
    let (server_url, server) = hanging_server(Some(
        "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n",
    ))
    .await;
    let provider = provider(&server_url);
    let cancel = CancellationToken::new();
    let mut stream = provider.stream(request(), cancel.clone());
    let first = timeout(FIXTURE_TIMEOUT, stream.next())
        .await
        .expect("first event deadline");
    assert!(matches!(first, Some(Ok(ModelEvent::BlockStart { .. }))));
    let second = timeout(FIXTURE_TIMEOUT, stream.next())
        .await
        .expect("second event deadline");
    assert!(matches!(second, Some(Ok(ModelEvent::TextDelta { .. }))));
    cancel.cancel();
    let item = timeout(FIXTURE_TIMEOUT, stream.next())
        .await
        .expect("cancel deadline")
        .unwrap();
    assert_eq!(item.unwrap_err().kind(), ErrorKind::Cancelled);
    drop(stream);
    let socket = timeout(FIXTURE_TIMEOUT, server)
        .await
        .expect("server join deadline")
        .unwrap();
    assert_peer_closes(socket).await;
}

#[tokio::test]
async fn errors_and_debug_never_contain_the_key_or_provider_text() {
    let body = format!(r#"{{"error":{{"code":400,"message":"provider secret text {SECRET}"}}}}"#);
    let error = failure(400, None, &body).await;
    for text in [format!("{error:?}"), error.to_string()] {
        assert!(!text.contains(SECRET));
        assert!(!text.contains("provider secret text"));
    }
    let detail = ProviderDetail::find(&error).unwrap().as_str();
    assert!(detail.starts_with("provider secret text"), "{detail}");
    assert!(!detail.contains(SECRET), "{detail}");
    let debug = format!("{:?}", provider("http://127.0.0.1:1"));
    assert!(!debug.contains(SECRET));
}

#[tokio::test]
async fn model_provider_reports_replay_capabilities() {
    let config = OpenRouterConfig::try_new(SECRET, MODEL).unwrap();
    let provider = model_provider(config).unwrap();
    let caps = provider.capabilities();
    assert!(caps.tool_calls && caps.thinking);
    assert_eq!(
        caps.replay_format,
        Some(ReplayFormat::OpenRouterReasoningDetailsV1)
    );
}

/// A long script arrives in many small events, so the wire may carry far more than the reply.
#[tokio::test]
async fn wire_overhead_is_allowed_where_as_much_reply_text_is_not() {
    const PART: usize = 7 * 1024 * 1024;
    let end = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let filler = "x".repeat(PART);
    let overhead = format!(": {filler}\n\n").repeat(10) + end;
    let server = serve(200, None, &overhead).await;
    let router = provider(&server.base_url());
    let items = collect(router.stream(request(), CancellationToken::new())).await;
    assert!(matches!(items.last(), Some(Ok(ModelEvent::Finish { .. }))));

    let text = format!(
        "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{filler}\"}}}}]}}\n\n"
    );
    let server = serve(200, None, &(text.repeat(10) + end)).await;
    let router = provider(&server.base_url());
    let items = collect(router.stream(request(), CancellationToken::new())).await;
    let error = items.last().unwrap().as_ref().unwrap_err();
    assert_eq!(error.kind(), agent::ErrorKind::InvalidResponse);
    assert_eq!(error.message(), "reply is too large");
}
