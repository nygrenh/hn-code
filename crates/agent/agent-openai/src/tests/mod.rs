//! Parser tests over recorded streams, split at every possible chunk boundary.
use crate::prelude::*;

use crate::{assemble::EventAssembler, status::http_error};
use agent::ServedModel;
use agent_http_base::SseDecoder;
use std::collections::VecDeque;

// Fixture files end at one newline; the blank line ends their last event.
const TEXT_USAGE: &str = concat!(include_str!("fixtures/text_usage.sse"), "\n");
const THINKING: &str = concat!(include_str!("fixtures/thinking.sse"), "\n");
const TOOL_CALLS: &str = concat!(include_str!("fixtures/tool_calls.sse"), "\n");

/// Feeds `chunks`, then the end of the body, returning events and any error.
fn parse(chunks: &[&[u8]]) -> (Vec<ModelEvent>, Option<ErrorKind>) {
    let mut decoder = SseDecoder::new();
    let mut assembler = EventAssembler::default();
    let mut events = VecDeque::new();
    for chunk in chunks {
        if let Err(error) = decoder.push(chunk) {
            return (events.into(), Some(http_error(error).kind()));
        }
        loop {
            match decoder.next_event() {
                Ok(Some(data)) => {
                    if let Err(error) = assembler.on_data(&data, &mut events) {
                        return (events.into(), Some(error.kind()));
                    }
                }
                Ok(None) => break,
                Err(error) => return (events.into(), Some(http_error(error).kind())),
            }
        }
    }
    let result = assembler.on_eof(&mut events);
    (events.into(), result.err().map(|error| error.kind()))
}

fn parse_str(stream: &str) -> (Vec<ModelEvent>, Option<ErrorKind>) {
    parse(&[stream.as_bytes()])
}

fn data_line(json: &str) -> String {
    format!("data: {json}\n\n")
}

fn block(index: u32) -> BlockIndex {
    BlockIndex::new(index)
}

fn id(text: &str) -> ProviderCallId {
    ProviderCallId::try_new(text).unwrap()
}

fn text_block_start(index: u32) -> ModelEvent {
    ModelEvent::BlockStart {
        index: block(index),
        kind: BlockKind::Text,
    }
}

fn text(index: u32, value: &str) -> ModelEvent {
    ModelEvent::TextDelta {
        index: block(index),
        text: value.to_owned(),
    }
}

fn start(call_id: &str, name: &str) -> ModelEvent {
    ModelEvent::ToolCallStart {
        call_id: id(call_id),
        name: ToolName::try_new(name).unwrap(),
    }
}

fn args(call_id: &str, json: &str) -> ModelEvent {
    ModelEvent::ToolArgsDelta {
        call_id: id(call_id),
        json: json.to_owned(),
    }
}

fn end(call_id: &str) -> ModelEvent {
    ModelEvent::ToolCallEnd {
        call_id: id(call_id),
    }
}

fn finish(reason: FinishReason) -> ModelEvent {
    ModelEvent::Finish { reason }
}

/// Events must not depend on where the network cut the bytes.
fn assert_fragmentation_invariant(stream: &str) {
    let bytes = stream.as_bytes();
    let whole = parse(&[bytes]);
    assert_eq!(whole.1, None);
    for split in 1..bytes.len() {
        let (left, right) = bytes.split_at(split);
        assert_eq!(parse(&[left, right]), whole, "split at byte {split}");
    }
    let single_bytes: Vec<&[u8]> = bytes.chunks(1).collect();
    assert_eq!(parse(&single_bytes), whole, "one byte at a time");
}

#[test]
fn text_fixture_yields_deltas_then_usage_then_finish() {
    let (events, error) = parse_str(TEXT_USAGE);
    assert_eq!(error, None);
    assert_eq!(
        events,
        [
            text_block_start(0),
            text(0, "Héllo"),
            text(0, " wörld ✓"),
            ModelEvent::Usage(TokenUsage {
                input: 11,
                output: 22,
                reasoning: 5,
                cache_read: 4,
                cache_write: 0,
                cost: None,
                upstream_cost: None,
            }),
            finish(FinishReason::EndTurn),
        ]
    );
}

#[test]
fn text_fixture_is_unchanged_by_fragmentation() {
    assert_fragmentation_invariant(TEXT_USAGE);
}

#[test]
fn crlf_line_endings_parse_like_lf() {
    let crlf = TEXT_USAGE.replace('\n', "\r\n");
    assert_eq!(parse_str(&crlf), parse_str(TEXT_USAGE));
    assert_fragmentation_invariant(&crlf);
}

#[test]
fn thinking_fixture_opens_a_new_block_per_kind_change_and_skips_comments() {
    let (events, error) = parse_str(THINKING);
    assert_eq!(error, None);
    let thinking_start = |index| ModelEvent::BlockStart {
        index: block(index),
        kind: BlockKind::Thinking,
    };
    let thinking = |index, value: &str| ModelEvent::ThinkingDelta {
        index: block(index),
        text: value.to_owned(),
    };
    assert_eq!(
        events,
        [
            thinking_start(0),
            thinking(0, "Let me "),
            thinking(0, "think."),
            text_block_start(1),
            text(1, "Answer"),
            thinking_start(2),
            thinking(2, "Again."),
            text_block_start(3),
            text(3, "Done"),
            finish(FinishReason::MaxTokens),
        ]
    );
}

#[test]
fn thinking_fixture_is_unchanged_by_fragmentation() {
    assert_fragmentation_invariant(THINKING);
}

#[test]
fn tool_call_fixture_assembles_interleaved_argument_deltas() {
    let (events, error) = parse_str(TOOL_CALLS);
    assert_eq!(error, None);
    assert_eq!(
        events,
        [
            text_block_start(0),
            text(0, "Reading."),
            start("call_a", "read_file"),
            start("call_b", "search"),
            args("call_b", "{\"pat"),
            args("call_a", "{\"path\":"),
            args("call_b", "tern\":\"x\"}"),
            args("call_a", "\"é.rs\"}"),
            end("call_a"),
            end("call_b"),
            ModelEvent::Usage(TokenUsage {
                input: 1,
                output: 2,
                ..TokenUsage::default()
            }),
            finish(FinishReason::ToolUse),
        ]
    );
}

#[test]
fn tool_call_fixture_is_unchanged_by_fragmentation() {
    assert_fragmentation_invariant(TOOL_CALLS);
}

#[test]
fn concatenated_argument_deltas_equal_the_provider_text() {
    let (events, _) = parse_str(TOOL_CALLS);
    let mut assembled = String::new();
    for event in events {
        if let ModelEvent::ToolArgsDelta { call_id, json } = event
            && call_id == id("call_a")
        {
            assembled.push_str(&json);
        }
    }
    assert_eq!(assembled, r#"{"path":"é.rs"}"#);
}

#[test]
fn arguments_before_the_call_id_are_held_until_the_call_starts() {
    let stream = [
        data_line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{}"}}]}}]}"#),
        data_line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c","function":{"name":"t"}}]}}]}"#),
        data_line(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#),
        data_line("[DONE]"),
    ]
    .concat();
    let (events, error) = parse_str(&stream);
    assert_eq!(error, None);
    assert_eq!(
        events,
        [
            start("c", "t"),
            args("c", "{}"),
            end("c"),
            finish(FinishReason::ToolUse)
        ]
    );
}

#[test]
fn a_new_id_at_the_same_index_is_a_new_call() {
    let stream = [
        data_line(r#"{"choices":[{"delta":{"tool_calls":[{"id":"a","function":{"name":"t","arguments":"1"}}]}}]}"#),
        data_line(r#"{"choices":[{"delta":{"tool_calls":[{"id":"b","function":{"name":"t","arguments":"2"}}]}}]}"#),
        data_line(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#),
    ]
    .concat();
    let (events, error) = parse_str(&stream);
    assert_eq!(error, None);
    assert_eq!(
        events,
        [
            start("a", "t"),
            args("a", "1"),
            end("a"),
            start("b", "t"),
            args("b", "2"),
            end("b"),
            finish(FinishReason::ToolUse),
        ]
    );
}

#[test]
fn a_tool_call_closes_the_open_text_block() {
    let stream = [
        data_line(r#"{"choices":[{"delta":{"content":"a"}}]}"#),
        data_line(r#"{"choices":[{"delta":{"tool_calls":[{"id":"c","function":{"name":"t"}}]}}]}"#),
        data_line(r#"{"choices":[{"delta":{"content":"b"}}]}"#),
        data_line(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#),
    ]
    .concat();
    let (events, _) = parse_str(&stream);
    assert_eq!(events.get(2), Some(&start("c", "t")));
    assert_eq!(events.get(3), Some(&text_block_start(1)));
}

#[test]
fn stop_after_tool_calls_is_reported_as_tool_use() {
    let stream = [
        data_line(r#"{"choices":[{"delta":{"tool_calls":[{"id":"c","function":{"name":"t"}}]}}]}"#),
        data_line(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#),
    ]
    .concat();
    let (events, _) = parse_str(&stream);
    assert_eq!(events.last(), Some(&finish(FinishReason::ToolUse)));
}

#[test]
fn max_tokens_with_a_tool_call_stays_max_tokens() {
    let stream = [
        data_line(r#"{"choices":[{"delta":{"tool_calls":[{"id":"c","function":{"name":"t"}}]}}]}"#),
        data_line(r#"{"choices":[{"delta":{},"finish_reason":"length"}]}"#),
    ]
    .concat();
    let (events, _) = parse_str(&stream);
    assert_eq!(events.last(), Some(&finish(FinishReason::MaxTokens)));
}

#[test]
fn finish_reasons_map_to_semantic_values() {
    for (wire, reason) in [
        ("stop", FinishReason::EndTurn),
        ("length", FinishReason::MaxTokens),
        ("content_filter", FinishReason::ContentFilter),
        ("something_new", FinishReason::Other),
    ] {
        let stream = data_line(&format!(
            r#"{{"choices":[{{"delta":{{}},"finish_reason":"{wire}"}}]}}"#
        ));
        assert_eq!(parse_str(&stream).0.last(), Some(&finish(reason)));
    }
}

#[test]
fn refusal_text_is_delivered_as_text() {
    let stream = [
        data_line(r#"{"choices":[{"delta":{"refusal":"no"}}]}"#),
        data_line(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#),
    ]
    .concat();
    assert_eq!(parse_str(&stream).0.get(1), Some(&text(0, "no")));
}

#[test]
fn done_without_a_finish_reason_finishes_as_other() {
    let (events, error) = parse_str("data: [DONE]\n\n");
    assert_eq!(error, None);
    assert_eq!(events, [finish(FinishReason::Other)]);
}

#[test]
fn finish_reason_without_done_finishes_at_end_of_body() {
    let stream = data_line(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#);
    assert_eq!(parse_str(&stream).0, [finish(FinishReason::EndTurn)]);
}

#[test]
fn stream_cut_before_finishing_is_a_transport_error() {
    let (events, error) = parse_str(&data_line(r#"{"choices":[{"delta":{"content":"a"}}]}"#));
    assert_eq!(events.len(), 2);
    assert_eq!(error, Some(ErrorKind::Transport));
}

#[test]
fn unterminated_last_event_is_discarded() {
    let (events, error) = parse_str(r#"data: {"choices":[{"delta":{"content":"a"}}]}"#);
    assert!(events.is_empty());
    assert_eq!(error, Some(ErrorKind::Transport));
}

#[test]
fn malformed_json_event_is_an_invalid_response() {
    let stream = format!(
        "{}data: {{not json\n\n",
        data_line(r#"{"choices":[{"delta":{"content":"a"}}]}"#)
    );
    let (events, error) = parse_str(&stream);
    assert_eq!(events, [text_block_start(0), text(0, "a")]);
    assert_eq!(error, Some(ErrorKind::InvalidResponse));
}

#[test]
fn invalid_utf8_event_is_an_invalid_response() {
    let (_, error) = parse(&[b"data: \xff\xfe\n\n"]);
    assert_eq!(error, Some(ErrorKind::InvalidResponse));
}

#[test]
fn several_choices_are_an_invalid_response() {
    let stream = data_line(r#"{"choices":[{"delta":{}},{"delta":{}}]}"#);
    assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
}

#[test]
fn tool_use_finish_without_a_call_is_an_invalid_response() {
    let stream = data_line(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#);
    assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
}

#[test]
fn tool_call_without_a_name_is_an_invalid_response() {
    let stream = [
        data_line(r#"{"choices":[{"delta":{"tool_calls":[{"id":"c"}]}}]}"#),
        data_line(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#),
    ]
    .concat();
    assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
}

#[test]
fn repeated_tool_call_id_is_an_invalid_response() {
    let stream = [
        data_line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c","function":{"name":"t"}}]}}]}"#),
        data_line(r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"c","function":{"name":"t"}}]}}]}"#),
    ]
    .concat();
    assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
}

#[test]
fn oversized_tool_call_name_and_id_are_invalid_responses() {
    let long = "x".repeat(200);
    for delta in [
        format!(r#"{{"id":"c","function":{{"name":"{long}"}}}}"#),
        format!(r#"{{"id":"{long}","function":{{"name":"t"}}}}"#),
    ] {
        let stream = data_line(&format!(
            r#"{{"choices":[{{"delta":{{"tool_calls":[{delta}]}}}}]}}"#
        ));
        assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
    }
}

#[test]
fn oversized_tool_arguments_are_an_invalid_response() {
    let fragment = "x".repeat(1024 * 1024);
    let delta = data_line(&format!(
        r#"{{"choices":[{{"delta":{{"tool_calls":[{{"id":"c","function":{{"name":"t","arguments":"{fragment}"}}}}]}}}}]}}"#
    ));
    let stream = delta.repeat(agent::MAX_TOOL_ARGS_BYTES / fragment.len() + 1);
    assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
}

fn call_line(index: u64, id: &str) -> String {
    data_line(&format!(
        r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":{index},"id":"{id}","function":{{"name":"t"}}}}]}}}}]}}"#
    ))
}

#[test]
fn many_tiny_tool_calls_keep_issuance_order() {
    let stream: String = (0..1000)
        .map(|index| call_line(index, &format!("c{index}")))
        .chain([data_line(
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        )])
        .collect();
    let (events, error) = parse_str(&stream);
    assert_eq!(error, None);
    let started: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ModelEvent::ToolCallStart { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    let expected: Vec<_> = (0..1000).map(|index| id(&format!("c{index}"))).collect();
    assert_eq!(started, expected);
}

#[test]
fn a_huge_sparse_index_is_accepted_without_allocating_by_it() {
    let stream = call_line(u64::from(u32::MAX), "c")
        + &data_line(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#);
    let (events, error) = parse_str(&stream);
    assert_eq!(error, None);
    assert!(events.contains(&ModelEvent::ToolCallEnd { call_id: id("c") }));
}

#[test]
fn many_empty_calls_exhaust_the_pending_budget() {
    let stream: String = (0..200_000)
        .map(|index| {
            data_line(&format!(
                r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":{index}}}]}}}}]}}"#
            ))
        })
        .collect();
    assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
}

#[test]
fn early_args_before_id_count_across_calls() {
    let fragment = "x".repeat(1024 * 1024);
    let stream: String = (0..9)
        .map(|index| {
            data_line(&format!(
                r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":{index},"function":{{"arguments":"{fragment}"}}}}]}}}}]}}"#
            ))
        })
        .collect();
    assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
}

#[test]
fn content_after_finishing_is_an_invalid_response() {
    let stream = [
        data_line(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#),
        data_line(r#"{"choices":[{"delta":{"content":"late"}}]}"#),
    ]
    .concat();
    assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
}

#[test]
fn repeated_finish_metadata_is_an_invalid_response() {
    let stream = [
        data_line(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#),
        data_line(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#),
    ]
    .concat();
    assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
}

#[test]
fn repeated_usage_metadata_is_an_invalid_response() {
    let usage = r#"{"choices":[],"usage":{"prompt_tokens":1,"completion_tokens":2}}"#;
    let stream = [data_line(usage), data_line(usage)].concat();
    assert_eq!(parse_str(&stream).1, Some(ErrorKind::InvalidResponse));
}

#[test]
fn unbounded_event_is_rejected_before_buffering_more() {
    let chunk = vec![b'x'; 1024 * 1024];
    let chunks: Vec<&[u8]> = std::iter::repeat_n(chunk.as_slice(), 9).collect();
    assert_eq!(parse(&chunks).1, Some(ErrorKind::InvalidResponse));
}

#[test]
fn in_stream_errors_are_classified() {
    for (error, kind) in [
        (
            r#"{"code":"context_length_exceeded"}"#,
            ErrorKind::ContextTooLarge,
        ),
        (
            r#"{"code":429,"message":"slow"}"#,
            ErrorKind::RateLimited { retry_after: None },
        ),
        (r#"{"code":401}"#, ErrorKind::Authentication),
        (r#"{"code":402}"#, ErrorKind::Billing),
        (r#"{"code":502}"#, ErrorKind::Unavailable),
        (r#"{"code":"invalid_api_key"}"#, ErrorKind::Authentication),
        (
            r#"{"code":"rate_limit_exceeded"}"#,
            ErrorKind::RateLimited { retry_after: None },
        ),
        (
            r#"{"type":"invalid_request_error"}"#,
            ErrorKind::InvalidRequest,
        ),
        (r#"{"message":"boom"}"#, ErrorKind::Unavailable),
    ] {
        let stream = data_line(&format!(r#"{{"error":{error}}}"#));
        assert_eq!(parse_str(&stream).1, Some(kind), "{error}");
    }
}

fn served(model: &str) -> ModelEvent {
    ModelEvent::Served {
        model: ServedModel::try_new(model).unwrap(),
        provider: None,
    }
}

#[test]
fn the_first_chunk_model_is_reported_once_as_served() {
    let stream = [
        data_line(r#"{"model":"","choices":[{"delta":{"content":"a"}}]}"#),
        data_line(r#"{"model":"gpt-4o-2024","choices":[{"delta":{"content":"b"}}]}"#),
        data_line(r#"{"model":"other","choices":[{"delta":{},"finish_reason":"stop"}]}"#),
    ]
    .concat();
    let (events, error) = parse_str(&stream);
    assert_eq!(error, None);
    assert_eq!(
        events,
        [
            text_block_start(0),
            text(0, "a"),
            served("gpt-4o-2024"),
            text(0, "b"),
            finish(FinishReason::EndTurn),
        ]
    );
}

#[test]
fn an_invalid_served_model_is_an_invalid_response() {
    let long = "m".repeat(agent::MAX_SERVED_MODEL_BYTES + 1);
    for model in [long.as_str(), "bad\nmodel"] {
        let stream = data_line(&format!(r#"{{"model":"{model}","choices":[]}}"#));
        assert_eq!(
            parse_str(&stream).1,
            Some(ErrorKind::InvalidResponse),
            "{model}"
        );
    }
}

#[test]
fn usage_carries_no_cost() {
    let usage = r#"{"choices":[],"usage":{"prompt_tokens":1,"completion_tokens":2,"cost":0.5}}"#;
    let (events, _) = parse_str(&[data_line(usage), data_line("[DONE]")].concat());
    let expected = TokenUsage {
        input: 1,
        output: 2,
        ..TokenUsage::default()
    };
    assert_eq!(events.first(), Some(&ModelEvent::Usage(expected)));
}

#[test]
fn a_call_cut_before_its_name_is_an_event_only_when_the_response_was_cut() {
    for (reason, cut) in [
        ("length", true),
        ("content_filter", true),
        ("tool_calls", false),
    ] {
        let stream = [
            data_line(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c"}]}}]}"#),
            data_line(&format!(
                r#"{{"choices":[{{"delta":{{}},"finish_reason":"{reason}"}}]}}"#
            )),
            "data: [DONE]\n\n".to_owned(),
        ]
        .concat();
        let (events, error) = parse_str(&stream);
        assert_eq!(events.contains(&ModelEvent::ToolCallCut), cut, "{reason}");
        assert_eq!(
            error,
            (!cut).then_some(ErrorKind::InvalidResponse),
            "{reason}"
        );
    }
}
