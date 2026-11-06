//! Snapshot tests for the OpenAI wire format: the request JSON built from a
//! [`ChatRequest`] and the internal types parsed back from mocked API
//! response bodies.
use crate::prelude::*;

use crate::provider::{RequestBody, build_messages, build_tools, parse_event, parse_response_body};
use std::time::Duration;

fn test_config() -> OpenAiConfig {
    OpenAiConfig::try_new("sk-test-key", "gpt-test", Duration::from_secs(30))
        .unwrap()
        .with_max_tokens(512)
        .unwrap()
        .with_temperature(0.4)
        .unwrap()
        .with_system_prompt("be terse and helpful")
        .unwrap()
}

#[test]
fn workspace_context_is_separate_from_the_current_user_message() {
    let config = test_config();
    let request = ChatRequest::try_new(TurnId::random().unwrap(), Vec::new(), "test my edits")
        .unwrap()
        .with_workspace_context("session branch tau/session/example; changed src/main.rs")
        .unwrap();
    let body = RequestBody::new(
        &config,
        build_messages(&config, &request),
        Vec::new(),
        false,
    );
    let value = to_json_value(&body);
    let messages = value.get("messages").unwrap().as_array().unwrap();
    let [_, workspace, user] = messages.as_slice() else {
        panic!("expected system, workspace, and user messages");
    };
    assert_eq!(workspace.get("role").unwrap(), "system");
    assert_eq!(
        workspace.get("content").unwrap(),
        request.workspace_context().unwrap()
    );
    assert_eq!(user.get("content").unwrap(), "test my edits");
}

/// Round-trips a value through JSON bytes into a `serde_json::Value`.
///
/// insta's own serializer does not understand `RawValue`'s internal marker
/// (used by `WireFunctionDefinition::parameters`), so it would leak as a
/// literal field instead of inlined JSON; going through real JSON bytes and
/// back resolves it like any other client of the wire format would see.
fn to_json_value<T: serde::Serialize>(value: &T) -> json_base::serde_json::Value {
    let bytes = json_base::serde_json::to_vec(value).unwrap();
    json_base::serde_json::from_slice(&bytes).unwrap()
}

fn weather_tool() -> ToolDefinition {
    ToolDefinition::try_new(
        "get_weather",
        "Looks up the current weather for a city.",
        r#"{"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}"#,
    )
    .unwrap()
}

#[test]
fn request_body_with_history_and_tool_activity_has_a_stable_wire_shape() {
    let config = test_config();
    let request_id = TurnId::random().unwrap();
    let history = vec![
        agent::ChatTurn::try_new(ChatRole::User, "what is the weather in Oslo?").unwrap(),
        agent::ChatTurn::try_new(ChatRole::Assistant, "let me check that for you").unwrap(),
    ];
    let call = ToolCall::try_new("call_1", "get_weather", r#"{"city":"Oslo"}"#).unwrap();
    let result = agent::ToolResult::try_new("call_1", r#"{"tempC":14}"#).unwrap();
    let activity = agent::ToolActivity::try_new(vec![call], vec![result]).unwrap();

    let request = ChatRequest::try_new(request_id, history, "so what should I wear?")
        .unwrap()
        .with_tools(vec![weather_tool()])
        .unwrap()
        .with_tool_activity(activity)
        .unwrap();

    let messages = build_messages(&config, &request);
    let tools = build_tools(request.tools()).unwrap();
    let body = RequestBody::new(&config, messages, tools, false);

    // Route through `serde_json::to_value` first: insta's own serializer
    // does not understand `RawValue`'s internal marker, so it would leak
    // as a literal field instead of inlined JSON.
    insta::assert_json_snapshot!(to_json_value(&body));
}

#[test]
fn streaming_request_body_sets_stream_options() {
    let config = test_config();
    let request_id = TurnId::random().unwrap();
    let request = ChatRequest::try_new(request_id, Vec::new(), "stream this, please").unwrap();

    let messages = build_messages(&config, &request);
    let tools = build_tools(request.tools()).unwrap();
    let body = RequestBody::new(&config, messages, tools, true);

    insta::assert_json_snapshot!(to_json_value(&body));
}

#[test]
fn text_response_parses_into_a_message_outcome() {
    let body = br#"{
        "choices": [{"message": {"content": "the weather is fine"}}],
        "usage": {"prompt_tokens": 12, "completion_tokens": 5, "total_tokens": 17}
    }"#;
    let ChatOutcome::Message(response) = parse_response_body(body).unwrap() else {
        panic!("expected a message outcome");
    };
    // `ChatResponse`'s own `Debug` redacts content length rather than text,
    // so snapshot the accessors directly to see the parsed content.
    insta::assert_debug_snapshot!((response.content(), response.usage()));
}

#[test]
fn tool_call_response_parses_into_a_tool_calls_outcome() {
    let body = br#"{
        "choices": [{
            "message": {
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "function": {"name": "get_weather", "arguments": "{\"city\":\"Oslo\"}"}
                }]
            }
        }]
    }"#;
    let ChatOutcome::ToolCalls(calls) = parse_response_body(body).unwrap() else {
        panic!("expected a tool-calls outcome");
    };
    let calls: Vec<_> = calls
        .iter()
        .map(|call| (call.id().as_str(), call.name(), call.arguments()))
        .collect();
    insta::assert_debug_snapshot!(calls);
}

#[test]
fn streaming_chunk_sequence_parses_into_deltas_then_done() {
    let events: Vec<_> = [
        br#"data: {"choices":[{"delta":{"content":"the "}}]}"#.as_slice(),
        br#"data: {"choices":[{"delta":{"content":"weather"}}]}"#.as_slice(),
        br#"data: {"choices":[{"delta":{}}],"usage":{"prompt_tokens":3,"completion_tokens":2,"total_tokens":5}}"#
            .as_slice(),
        br#"data: [DONE]"#.as_slice(),
    ]
    .into_iter()
    .map(|event| parse_event(event).unwrap())
    .collect();

    insta::assert_debug_snapshot!(events);
}
