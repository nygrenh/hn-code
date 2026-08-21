use crate::prelude::*;

use crate::provider::{MAX_ATTEMPTS, RETRY_BACKOFF};
use futures_util::StreamExt;
use std::{error::Error as StdError, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
    task::{JoinError, JoinHandle},
    time::timeout,
};

const FIXTURE_TIMEOUT: Duration = Duration::from_secs(1);

mod snapshots;

fn expect_message(outcome: ChatOutcome) -> ChatResponse {
    let ChatOutcome::Message(response) = outcome else {
        panic!("expected a message outcome, got tool calls");
    };
    response
}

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
    let response = expect_message(
        provider
            .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
            .await
            .unwrap(),
    );
    let request = join_fixture(request).await;
    assert_eq!(response.content(), "hello from the model");
    assert!(request.contains("authorization: Bearer sk-test-secret"));
    assert!(request.contains(r#""model":"gpt-test""#));
    assert!(request.contains(r#""content":"hello""#));
}

#[tokio::test]
async fn unset_model_parameters_are_omitted_from_the_request_body() {
    let (base_url, request) = mock_response(
        "200 OK",
        r#"{"choices":[{"message":{"content":"ok"}}]}"#,
        None,
    )
    .await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let _response = provider
        .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap();
    let request = join_fixture(request).await;
    assert!(!request.contains("max_tokens"));
    assert!(!request.contains("temperature"));
}

#[tokio::test]
async fn set_model_parameters_are_sent_and_usage_is_parsed() {
    let (base_url, request) = mock_response(
        "200 OK",
        r#"{"choices":[{"message":{"content":"ok"}}],"usage":{"prompt_tokens":11,"completion_tokens":22,"total_tokens":33}}"#,
        None,
    )
    .await;
    let config =
        OpenAiConfig::try_new_with_base_url("key", "model", Some(base_url), Duration::from_secs(2))
            .unwrap()
            .with_max_tokens(512)
            .unwrap()
            .with_temperature(0.5)
            .unwrap();
    let provider = OpenAiProvider::new(config).unwrap();
    let response = expect_message(
        provider
            .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
            .await
            .unwrap(),
    );
    let request = join_fixture(request).await;
    assert!(request.contains(r#""max_tokens":512"#));
    assert!(request.contains(r#""temperature":0.5"#));
    let usage = response.usage().expect("usage should be parsed");
    assert_eq!(usage.prompt_tokens, 11);
    assert_eq!(usage.completion_tokens, 22);
    assert_eq!(usage.total_tokens, 33);
}

#[tokio::test]
async fn missing_usage_is_tolerated() {
    let (base_url, request) = mock_response(
        "200 OK",
        r#"{"choices":[{"message":{"content":"ok"}}]}"#,
        None,
    )
    .await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let response = expect_message(
        provider
            .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
            .await
            .unwrap(),
    );
    assert!(response.usage().is_none());
    let _ = join_fixture(request).await;
}

#[tokio::test]
async fn system_prompt_is_sent_first_when_configured() {
    let (base_url, request) = mock_response(
        "200 OK",
        r#"{"choices":[{"message":{"content":"ok"}}]}"#,
        None,
    )
    .await;
    let config =
        OpenAiConfig::try_new_with_base_url("key", "model", Some(base_url), Duration::from_secs(2))
            .unwrap()
            .with_system_prompt("be terse")
            .unwrap();
    let provider = OpenAiProvider::new(config).unwrap();
    let _response = provider
        .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap();
    let request = join_fixture(request).await;
    let system_index = request.find(r#""role":"system","content":"be terse""#);
    let user_index = request.find(r#""role":"user","content":"hello""#);
    assert!(system_index.is_some());
    assert!(user_index.is_some());
    assert!(system_index < user_index);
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
async fn tools_are_sent_and_tool_calls_are_parsed_from_the_response() {
    let (base_url, request) = mock_response(
        "200 OK",
        r#"{"choices":[{"message":{"content":null,"tool_calls":[{"id":"call-1","type":"function","function":{"name":"run_command","arguments":"{\"command\":\"ls\"}"}}]}}]}"#,
        None,
    )
    .await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let tool = ToolDefinition::try_new(
        "run_command",
        "runs a shell command",
        r#"{"type":"object","properties":{"command":{"type":"string"}}}"#,
    )
    .unwrap();
    let outcome = provider
        .complete(
            ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "list files")
                .unwrap()
                .with_tools(vec![tool])
                .unwrap(),
        )
        .await
        .unwrap();
    let ChatOutcome::ToolCalls(calls) = outcome else {
        panic!("expected a tool-call outcome");
    };
    assert_eq!(calls.len(), 1);
    let call = calls.first().expect("one tool call");
    assert_eq!(call.id().as_str(), "call-1");
    assert_eq!(call.name(), "run_command");
    assert_eq!(call.arguments(), r#"{"command":"ls"}"#);

    let sent = join_fixture(request).await;
    assert!(sent.contains(r#""name":"run_command""#));
    assert!(sent.contains(r#""type":"function""#));
    assert!(sent.contains(r#""properties":{"command":{"type":"string"}}"#));
}

#[tokio::test]
async fn tool_activity_is_sent_as_assistant_and_tool_messages() {
    let (base_url, request) = mock_response(
        "200 OK",
        r#"{"choices":[{"message":{"content":"done"}}]}"#,
        None,
    )
    .await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let call = agent::ToolCall::try_new("call-1", "run_command", r#"{"command":"ls"}"#).unwrap();
    let result = agent::ToolResult::try_new("call-1", "file.txt").unwrap();
    let activity = agent::ToolActivity::try_new(vec![call], vec![result]).unwrap();
    let request_value = ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "list files")
        .unwrap()
        .with_tool_activity(activity)
        .unwrap();
    let response = expect_message(provider.complete(request_value).await.unwrap());
    assert_eq!(response.content(), "done");

    let sent = join_fixture(request).await;
    assert!(sent.contains(r#""role":"assistant","tool_calls":[{"id":"call-1""#));
    assert!(sent.contains(r#""role":"tool","content":"file.txt","tool_call_id":"call-1""#));
}

#[tokio::test]
async fn invalid_tool_parameters_schema_is_rejected_before_the_request_is_sent() {
    let provider = provider_for("http://127.0.0.1:1".to_owned(), Duration::from_secs(2));
    let tool = ToolDefinition::try_new("run_command", "runs a shell command", "not json").unwrap();
    let error = provider
        .complete(
            ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello")
                .unwrap()
                .with_tools(vec![tool])
                .unwrap(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind(), agent::ErrorKind::Internal);
}

#[tokio::test]
async fn status_errors_are_safe_and_semantic() {
    for (status, kind, connections) in [
        ("401 Unauthorized", agent::ErrorKind::Authentication, 1),
        (
            "429 Too Many Requests",
            agent::ErrorKind::RateLimited,
            MAX_ATTEMPTS,
        ),
        (
            "500 Internal Server Error",
            agent::ErrorKind::Unavailable,
            MAX_ATTEMPTS,
        ),
        ("400 Bad Request", agent::ErrorKind::RequestFailed, 1),
    ] {
        let (base_url, request) =
            mock_response_repeated(status, r#"{"error":"sk-secret"}"#, None, connections).await;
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
async fn retryable_failure_recovers_on_a_later_attempt() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let request = tokio::spawn(async move {
        for status in ["503 Service Unavailable", "200 OK"] {
            let (mut stream, _) = timeout(FIXTURE_TIMEOUT, listener.accept())
                .await
                .expect("mock server accept deadline")
                .unwrap();
            let body = if status == "200 OK" {
                r#"{"choices":[{"message":{"content":"recovered"}}]}"#
            } else {
                "{}"
            };
            let mut buffer = [0_u8; 1024];
            loop {
                let count = timeout(FIXTURE_TIMEOUT, stream.read(&mut buffer))
                    .await
                    .expect("mock server read deadline")
                    .unwrap();
                if count == 0 {
                    break;
                }
                if buffer
                    .get(..count)
                    .unwrap_or(&[])
                    .windows(4)
                    .any(|window| window == b"\r\n\r\n")
                {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            timeout(FIXTURE_TIMEOUT, stream.write_all(response.as_bytes()))
                .await
                .expect("mock server write deadline")
                .unwrap();
        }
    });
    let provider = provider_for(base_url, Duration::from_secs(2));
    let response = expect_message(
        provider
            .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
            .await
            .unwrap(),
    );
    assert_eq!(response.content(), "recovered");
    join_fixture(request).await;
}

#[tokio::test]
async fn non_retryable_failure_does_not_reconnect() {
    let (base_url, request) = mock_response("401 Unauthorized", "{}", None).await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let error = provider
        .complete(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap_err();
    assert_eq!(error.kind(), agent::ErrorKind::Authentication);
    // The mock server only accepts one connection; if the provider retried,
    // this join would hang until the fixture deadline and panic.
    let _ = join_fixture(request).await;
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
    // Every retry attempt reaches the same still-listening socket (the OS
    // backlog accepts the TCP handshake even though the fixture never calls
    // `accept()` again), so this must budget for all MAX_ATTEMPTS timeouts
    // plus the full retry backoff, not just one attempt.
    let retry_budget: Duration = Duration::from_millis(200)
        + RETRY_BACKOFF.iter().sum::<Duration>()
        + Duration::from_secs(2);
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
        drop(timeout(retry_budget, release_receiver).await);
    });
    let provider = provider_for(base_url, Duration::from_millis(30));
    let result = timeout(
        retry_budget,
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

#[tokio::test]
async fn stream_ordered_multi_delta_concatenation_is_correct() {
    let body = format!(
        "{}{}{}{SSE_DONE}",
        sse_event(r#"{"choices":[{"delta":{"content":"Hel"}}]}"#),
        sse_event(r#"{"choices":[{"delta":{"content":"lo, "}}]}"#),
        sse_event(r#"{"choices":[{"delta":{"content":"world"}}]}"#),
    );
    let (base_url, request) = mock_sse_response(body).await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let mut stream = provider
        .stream(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap();
    let mut collected = String::new();
    while let Some(item) = stream.next().await {
        collected.push_str(&item.unwrap().text);
    }
    assert_eq!(collected, "Hello, world");
    join_fixture(request).await;
}

#[tokio::test]
async fn stream_final_delta_carries_usage_when_reported() {
    let body = format!(
        "{}{}{SSE_DONE}",
        sse_event(r#"{"choices":[{"delta":{"content":"hi"}}]}"#),
        sse_event(
            r#"{"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":1,"total_tokens":4}}"#
        ),
    );
    let (base_url, request) = mock_sse_response(body).await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let mut stream = provider
        .stream(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap();
    let first = stream.next().await.unwrap().unwrap();
    assert_eq!(first.text, "hi");
    assert_eq!(first.usage, None);
    let usage_delta = stream.next().await.unwrap().unwrap();
    assert_eq!(usage_delta.text, "");
    assert_eq!(
        usage_delta.usage,
        Some(agent::ChatUsage {
            prompt_tokens: 3,
            completion_tokens: 1,
            total_tokens: 4,
        })
    );
    assert!(stream.next().await.is_none());
    join_fixture(request).await;
}

#[tokio::test]
async fn stream_clean_done_termination_yields_no_trailing_error() {
    let body = format!(
        "{}{SSE_DONE}",
        sse_event(r#"{"choices":[{"delta":{"content":"ok"}}]}"#)
    );
    let (base_url, request) = mock_sse_response(body).await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let stream = provider
        .stream(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap();
    let mut items: Vec<_> = stream.collect().await;
    assert_eq!(items.len(), 1);
    items.remove(0).unwrap();
    join_fixture(request).await;
}

#[tokio::test]
async fn stream_malformed_fragment_mid_stream_is_terminal_with_no_reconnect() {
    let body = format!(
        "{}{}",
        sse_event(r#"{"choices":[{"delta":{"content":"ok"}}]}"#),
        sse_event("not json"),
    );
    let (base_url, request) = mock_sse_response(body).await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let mut stream = provider
        .stream(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap();
    let first = stream.next().await.unwrap().unwrap();
    assert_eq!(first.text, "ok");
    let error = stream.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind(), agent::ErrorKind::InvalidResponse);
    assert!(stream.next().await.is_none());
    // The mock server only accepts one connection; if the provider
    // reconnected after the first delta, this join would hang until the
    // fixture deadline and panic.
    let _ = join_fixture(request).await;
}

#[tokio::test]
async fn stream_connection_failure_before_first_delta_retries() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let sse_body = format!(
        "{}{SSE_DONE}",
        sse_event(r#"{"choices":[{"delta":{"content":"recovered"}}]}"#)
    );
    let request = tokio::spawn(async move {
        for attempt in 0..2 {
            let (mut stream, _) = timeout(FIXTURE_TIMEOUT, listener.accept())
                .await
                .expect("mock server accept deadline")
                .unwrap();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = timeout(FIXTURE_TIMEOUT, stream.read(&mut buffer))
                    .await
                    .expect("mock server read deadline")
                    .unwrap();
                if count == 0
                    || buffer
                        .get(..count)
                        .unwrap_or(&[])
                        .windows(4)
                        .any(|window| window == b"\r\n\r\n")
                {
                    break;
                }
            }
            let response = if attempt == 0 {
                "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_owned()
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse_body}",
                    sse_body.len()
                )
            };
            timeout(FIXTURE_TIMEOUT, stream.write_all(response.as_bytes()))
                .await
                .expect("mock server write deadline")
                .unwrap();
        }
    });
    let provider = provider_for(base_url, Duration::from_secs(2));
    let mut stream = provider
        .stream(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap();
    let first = stream.next().await.unwrap().unwrap();
    assert_eq!(first.text, "recovered");
    assert!(stream.next().await.is_none());
    join_fixture(request).await;
}

#[tokio::test]
async fn stream_cumulative_size_bound_is_enforced_across_many_deltas() {
    // Each event carries a small delta; the total exceeds the 256 KiB
    // response bound only once enough events have accumulated.
    let one_event = sse_event(&format!(
        r#"{{"choices":[{{"delta":{{"content":"{}"}}}}]}}"#,
        "x".repeat(500)
    ));
    let event_count = (256 * 1024 / one_event.len()) + 4;
    let body: String = std::iter::repeat_n(one_event, event_count).collect();
    let (base_url, request) = mock_sse_response(body).await;
    let provider = provider_for(base_url, Duration::from_secs(2));
    let mut stream = provider
        .stream(ChatRequest::try_new(RequestId::new().unwrap(), Vec::new(), "hello").unwrap())
        .await
        .unwrap();
    let mut saw_error = false;
    while let Some(item) = stream.next().await {
        match item {
            Ok(_) => {}
            Err(error) => {
                assert_eq!(error.kind(), agent::ErrorKind::RequestFailed);
                saw_error = true;
                break;
            }
        }
    }
    assert!(
        saw_error,
        "expected the cumulative size bound to be enforced"
    );
    assert!(stream.next().await.is_none());
    let _ = join_fixture(request).await;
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
    OpenAiConfig::try_new("key", "model", Duration::from_secs(1))
        .unwrap()
        .with_max_tokens(0)
        .unwrap_err();
    OpenAiConfig::try_new("key", "model", Duration::from_secs(1))
        .unwrap()
        .with_temperature(-0.1)
        .unwrap_err();
    OpenAiConfig::try_new("key", "model", Duration::from_secs(1))
        .unwrap()
        .with_temperature(2.1)
        .unwrap_err();
    OpenAiConfig::try_new("key", "model", Duration::from_secs(1))
        .unwrap()
        .with_temperature(f32::NAN)
        .unwrap_err();
    OpenAiConfig::try_new("key", "model", Duration::from_secs(1))
        .unwrap()
        .with_system_prompt("")
        .unwrap_err();
    let configured = OpenAiConfig::try_new("key", "model", Duration::from_secs(1))
        .unwrap()
        .with_max_tokens(128)
        .unwrap()
        .with_temperature(0.7)
        .unwrap();
    assert_eq!(configured.max_tokens(), Some(128));
    assert_eq!(configured.temperature(), Some(0.7));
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
    let (base_url, request) = mock_response_repeated(status, body, expected_secret, 1).await;
    (base_url, request)
}

/// Serves `connections` sequential requests with the same status/body,
/// returning the last captured request. Used for retryable statuses, where
/// the provider reconnects once per attempt.
async fn mock_response_repeated(
    status: &str,
    body: &str,
    expected_secret: Option<&str>,
    connections: u32,
) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let status = status.to_owned();
    let body = body.to_owned();
    let expected_secret = expected_secret.map(str::to_owned);
    let request = tokio::spawn(async move {
        let mut last_request = String::new();
        for _ in 0..connections {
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
                request.extend_from_slice(
                    buffer.get(..count).expect("read count fits request buffer"),
                );
                if request.windows(4).any(|window| window == b"\r\n\r\n") || count == 0 {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&request).into_owned();
            if let Some(secret) = &expected_secret {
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
            last_request = request;
        }
        last_request
    });
    (base_url, request)
}

/// Formats one SSE event carrying a `data:` line, terminated by a blank line.
fn sse_event(json: &str) -> String {
    format!("data: {json}\n\n")
}

const SSE_DONE: &str = "data: [DONE]\n\n";

/// Serves one SSE response with the given pre-formatted body.
async fn mock_sse_response(body: String) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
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
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
