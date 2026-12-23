#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::*;

fn detail_text(index: u64, text: &str, signature: Value) -> Value {
    json!({"type": "reasoning.text", "text": text, "signature": signature,
           "id": "r1", "format": "anthropic-claude-v1", "index": index})
}

/// A round with reasoning, text, one tool call and OpenRouter's usage chunk.
fn full_transcript() -> String {
    [
        ": OPENROUTER PROCESSING\n\n".to_owned(),
        data(&json!({"id": "gen-1", "model": "anthropic/claude-4.5-sonnet-20250929",
            "provider": "Anthropic", "choices": [{"index": 0, "delta": {"role": "assistant",
            "reasoning": "Let me ", "reasoning_details": [detail_text(0, "Let me ", Value::Null)]}}]})),
        data(&json!({"model": "anthropic/claude-4.5-sonnet-20250929", "choices": [{"delta": {
            "reasoning": "think.", "reasoning_details": [detail_text(0, "think.", json!("sig-1"))]}}]})),
        data(&json!({"choices": [{"delta": {"content": "Reading."}}]})),
        data(&json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_1",
            "type": "function", "function": {"name": "read_file", "arguments": "{\"pa"}}]}}]})),
        data(&json!({"choices": [{"delta": {"tool_calls": [{"index": 0,
            "function": {"arguments": "th\":\"a\"}"}}]}, "finish_reason": "tool_calls",
            "native_finish_reason": "tool_use"}]})),
        data(&json!({"choices": [{"index": 0, "delta": {"content": "", "role": "assistant"},
            "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 100,
            "completion_tokens": 40, "total_tokens": 140,
            "prompt_tokens_details": {"cached_tokens": 60, "cache_write_tokens": 10},
            "completion_tokens_details": {"reasoning_tokens": 12}, "cost": 0.000_123_4,
            "is_byok": false, "cost_details": {"upstream_inference_cost": null}}})),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat()
}

#[test]
fn full_round_yields_ordered_events_with_replay_served_and_cost() {
    let events = assemble(&full_transcript()).unwrap();
    let call_id = ProviderCallId::try_new("call_1").unwrap();
    let thinking = BlockIndex::new(0);
    let text = BlockIndex::new(1);
    let [
        start_thinking,
        think_1,
        think_2,
        start_text,
        text_delta,
        call_start,
        args_1,
        args_2,
        call_end,
        served,
        replay,
        usage,
        finish,
    ] = events.as_slice()
    else {
        panic!("unexpected events: {events:?}");
    };
    assert_eq!(
        *start_thinking,
        ModelEvent::BlockStart {
            index: thinking,
            kind: BlockKind::Thinking
        }
    );
    assert_eq!(
        (think_1, think_2),
        (
            &ModelEvent::ThinkingDelta {
                index: thinking,
                text: "Let me ".to_owned()
            },
            &ModelEvent::ThinkingDelta {
                index: thinking,
                text: "think.".to_owned()
            }
        )
    );
    assert_eq!(
        *start_text,
        ModelEvent::BlockStart {
            index: text,
            kind: BlockKind::Text
        }
    );
    assert_eq!(
        *text_delta,
        ModelEvent::TextDelta {
            index: text,
            text: "Reading.".to_owned()
        }
    );
    assert!(matches!(call_start, ModelEvent::ToolCallStart { call_id: id, .. } if *id == call_id));
    assert!(matches!(args_1, ModelEvent::ToolArgsDelta { json, .. } if json == "{\"pa"));
    assert!(matches!(args_2, ModelEvent::ToolArgsDelta { json, .. } if json == "th\":\"a\"}"));
    assert_eq!(*call_end, ModelEvent::ToolCallEnd { call_id });
    let ModelEvent::Served { model, provider } = served else {
        panic!("expected served, got {served:?}");
    };
    assert_eq!(model.as_str(), "anthropic/claude-4.5-sonnet-20250929");
    assert_eq!(provider.as_ref().map(|p| p.as_str()), Some("Anthropic"));
    let ModelEvent::ReplayState(state) = replay else {
        panic!("expected replay state, got {replay:?}");
    };
    assert_eq!(state.format(), ReplayFormat::OpenRouterReasoningDetailsV1);
    let merged: Value = serde_json::from_str(state.json()).unwrap();
    assert_eq!(
        merged,
        json!([detail_text(0, "Let me think.", json!("sig-1"))])
    );
    assert_eq!(
        *usage,
        ModelEvent::Usage(TokenUsage {
            input: 100,
            output: 40,
            reasoning: 12,
            cache_read: 60,
            cache_write: 10,
            cost: Some(PicoUsd::from_pico(123_400_000)),
            upstream_cost: None,
        })
    );
    assert_eq!(
        *finish,
        ModelEvent::Finish {
            reason: FinishReason::ToolUse
        }
    );
}

#[test]
fn detail_text_is_thinking_when_plain_reasoning_is_absent() {
    let transcript = [
        data(&json!({"choices": [{"delta": {"reasoning_details": [
            {"type": "reasoning.summary", "summary": "Sum", "index": 0},
            {"type": "reasoning.encrypted", "data": "ab", "index": 1}]}}]})),
        data(&json!({"choices": [{"delta": {"reasoning_details": [
            {"type": "reasoning.encrypted", "data": "cd", "index": 1}]}, "finish_reason": "stop"}]})),
    ]
    .concat();
    let events = assemble(&transcript).unwrap();
    assert_eq!(
        events[1],
        ModelEvent::ThinkingDelta {
            index: BlockIndex::new(0),
            text: "Sum".to_owned()
        }
    );
    let state = events
        .iter()
        .find_map(|event| match event {
            ModelEvent::ReplayState(state) => Some(state.clone()),
            _ => None,
        })
        .unwrap();
    let merged: Value = serde_json::from_str(state.json()).unwrap();
    assert_eq!(
        merged,
        json!([{"type": "reasoning.summary", "summary": "Sum", "index": 0},
               {"type": "reasoning.encrypted", "data": "abcd", "index": 1}])
    );
    assert_eq!(
        events.last(),
        Some(&ModelEvent::Finish {
            reason: FinishReason::EndTurn
        })
    );
}

#[test]
fn a_plain_round_has_no_replay_served_or_usage() {
    let events = assemble(&data(
        &json!({"choices": [{"delta": {"content": "hi"}, "finish_reason": "stop"}]}),
    ))
    .unwrap();
    assert_eq!(events.len(), 3);
    assert!(!events.iter().any(|event| matches!(
        event,
        ModelEvent::ReplayState(_) | ModelEvent::Served { .. } | ModelEvent::Usage(_)
    )));
}

#[test]
fn merger_concatenates_by_index_and_type_and_keeps_order() {
    let mut merger = DetailsMerger::default();
    for piece in [
        json!({"type": "reasoning.text", "text": "a", "index": 0, "signature": null, "id": null}),
        json!({"type": "reasoning.encrypted", "data": "x", "index": 1}),
        json!({"type": "reasoning.text", "text": "b", "index": 0, "signature": "s", "id": "r0"}),
        json!({"type": "reasoning.text", "text": "c", "index": 2, "extra": 1}),
        json!({"type": "reasoning.summary", "summary": "s1"}),
        json!({"type": "reasoning.summary", "summary": "s2"}),
    ] {
        merger.push(piece).unwrap();
    }
    let merged: Value = serde_json::from_str(merger.finish().unwrap().json()).unwrap();
    assert_eq!(
        merged,
        json!([
            {"type": "reasoning.text", "text": "ab", "index": 0, "signature": "s", "id": "r0"},
            {"type": "reasoning.encrypted", "data": "x", "index": 1},
            {"type": "reasoning.text", "text": "c", "index": 2, "extra": 1},
            {"type": "reasoning.summary", "summary": "s1s2"},
        ])
    );
}

#[test]
fn merger_rejects_a_non_object_piece() {
    let error = DetailsMerger::default().push(json!("text")).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidResponse);
}

#[test]
fn oversize_replay_state_is_dropped_and_the_round_continues() {
    let big = "x".repeat(MAX_REPLAY_STATE_BYTES);
    let transcript = [
        data(&json!({"choices": [{"delta": {"reasoning_details": [
            {"type": "reasoning.encrypted", "data": big, "index": 0}]}}]})),
        data(&json!({"choices": [{"delta": {"content": "ok"}, "finish_reason": "stop"}]})),
    ]
    .concat();
    let events = assemble(&transcript).unwrap();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ModelEvent::ReplayState(_)))
    );
    assert_eq!(
        events.last(),
        Some(&ModelEvent::Finish {
            reason: FinishReason::EndTurn
        })
    );
}

#[test]
fn mid_stream_error_is_classified_by_its_code() {
    let cases = [
        (json!(502), "upstream down", ErrorKind::Unavailable),
        (json!(402), "out of credits", ErrorKind::Billing),
        (
            json!(429),
            "slow down",
            ErrorKind::RateLimited { retry_after: None },
        ),
        (
            json!(400),
            "This endpoint's maximum context length is 8192 tokens",
            ErrorKind::ContextTooLarge,
        ),
        (json!("weird"), "?", ErrorKind::Unavailable),
    ];
    for (code, message, expected) in cases {
        let transcript = [
            data(&json!({"choices": [{"delta": {"content": "partial"}}]})),
            data(
                &json!({"id": "cmpl-1", "object": "chat.completion.chunk", "provider": "openai",
                "error": {"code": code, "message": message},
                "choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "error"}]}),
            ),
        ]
        .concat();
        assert_eq!(assemble(&transcript).unwrap_err(), expected, "{message}");
    }
}

#[test]
fn error_finish_without_an_error_object_is_unavailable() {
    let transcript = data(&json!({"choices": [{"delta": {}, "finish_reason": "error"}]}));
    assert_eq!(assemble(&transcript).unwrap_err(), ErrorKind::Unavailable);
}

#[test]
fn an_error_as_the_only_event_is_classified() {
    let transcript = data(&json!({"error": {"code": 401, "message": "bad key"}}));
    assert_eq!(
        assemble(&transcript).unwrap_err(),
        ErrorKind::Authentication
    );
}

#[test]
fn content_after_finish_is_invalid() {
    let transcript = [
        data(&json!({"choices": [{"delta": {"content": "a"}, "finish_reason": "stop"}]})),
        data(&json!({"choices": [{"delta": {"content": "b"}, "finish_reason": "stop"}]})),
    ]
    .concat();
    assert_eq!(
        assemble(&transcript).unwrap_err(),
        ErrorKind::InvalidResponse
    );
}

#[test]
fn data_after_done_and_repeated_usage_are_invalid() {
    let after_done = format!(
        "data: [DONE]\n\n{}",
        data(&json!({"choices": [{"delta": {"content": "a"}}]}))
    );
    assert_eq!(
        assemble(&after_done).unwrap_err(),
        ErrorKind::InvalidResponse
    );
    let usage = json!({"choices": [], "usage": {"prompt_tokens": 1}});
    let twice = [data(&usage), data(&usage)].concat();
    assert_eq!(assemble(&twice).unwrap_err(), ErrorKind::InvalidResponse);
}

#[test]
fn eof_without_finish_is_transport() {
    let transcript = data(&json!({"choices": [{"delta": {"content": "cut"}}]}));
    assert_eq!(assemble(&transcript).unwrap_err(), ErrorKind::Transport);
    assert_eq!(assemble("").unwrap_err(), ErrorKind::Transport);
}

#[test]
fn malformed_chunk_is_invalid() {
    assert_eq!(
        assemble("data: {not json\n\n").unwrap_err(),
        ErrorKind::InvalidResponse
    );
}

#[test]
fn cost_parsing_tolerates_exponents_and_skips_bad_values() {
    let cases = [
        (
            json!(1.2e-5),
            json!(0.5),
            Some(12_000_000),
            Some(500_000_000_000),
        ),
        (json!(0), Value::Null, Some(0), None),
        (Value::Null, Value::Null, None, None),
        (json!(-1), json!("abc"), None, None),
    ];
    for (cost, upstream, expected, expected_upstream) in cases {
        let transcript = data(&json!({"choices": [{"delta": {}, "finish_reason": "stop"}],
            "usage": {"cost": cost, "cost_details": {"upstream_inference_cost": upstream}}}));
        let events = assemble(&transcript).unwrap();
        let usage = events
            .iter()
            .find_map(|event| match event {
                ModelEvent::Usage(usage) => Some(*usage),
                _ => None,
            })
            .unwrap();
        assert_eq!(usage.cost, expected.map(PicoUsd::from_pico), "{cost}");
        assert_eq!(
            usage.upstream_cost,
            expected_upstream.map(PicoUsd::from_pico)
        );
    }
}

#[test]
fn an_unrepresentable_served_model_is_left_out() {
    let transcript = data(&json!({"model": "bad\nname", "provider": "x",
        "choices": [{"delta": {"content": "a"}, "finish_reason": "stop"}]}));
    let events = assemble(&transcript).unwrap();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ModelEvent::Served { .. }))
    );
}

#[test]
fn length_finish_is_max_tokens() {
    let transcript =
        data(&json!({"choices": [{"delta": {"content": "a"}, "finish_reason": "length"}]}));
    assert_eq!(
        assemble(&transcript).unwrap().last(),
        Some(&ModelEvent::Finish {
            reason: FinishReason::MaxTokens
        })
    );
}

fn call_data(index: u64, id: Option<&str>, name: Option<&str>, args: Option<&str>) -> String {
    let mut call = json!({"index": index});
    if let Some(id) = id {
        call["id"] = json!(id);
    }
    let mut function = json!({});
    if let Some(name) = name {
        function["name"] = json!(name);
    }
    if let Some(args) = args {
        function["arguments"] = json!(args);
    }
    call["function"] = function;
    data(&json!({"choices": [{"delta": {"tool_calls": [call]}}]}))
}

#[test]
fn many_tiny_tool_calls_keep_issuance_order() {
    let transcript: String = (0..1000)
        .map(|index| call_data(index, Some(&format!("c{index}")), Some("t"), None))
        .chain([data(
            &json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        )])
        .collect();
    let started: Vec<_> = assemble(&transcript)
        .unwrap()
        .into_iter()
        .filter_map(|event| match event {
            ModelEvent::ToolCallStart { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect();
    let expected: Vec<_> = (0..1000)
        .map(|index| ProviderCallId::try_new(format!("c{index}")).unwrap())
        .collect();
    assert_eq!(started, expected);
}

#[test]
fn a_huge_sparse_index_is_accepted_without_allocating_by_it() {
    let transcript = call_data(u64::from(u32::MAX), Some("c"), Some("t"), None)
        + &data(&json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}));
    let events = assemble(&transcript).unwrap();
    assert!(events.contains(&ModelEvent::ToolCallEnd {
        call_id: ProviderCallId::try_new("c").unwrap()
    }));
}

#[test]
fn many_empty_calls_exhaust_the_pending_budget() {
    let transcript: String = (0..200_000)
        .map(|index| call_data(index, None, None, None))
        .collect();
    assert_eq!(assemble(&transcript), Err(ErrorKind::InvalidResponse));
}

#[test]
fn early_args_before_id_count_across_calls() {
    let fragment = "x".repeat(1024 * 1024);
    let transcript: String = (0..9)
        .map(|index| call_data(index, None, None, Some(&fragment)))
        .collect();
    assert_eq!(assemble(&transcript), Err(ErrorKind::InvalidResponse));
}

proptest! {
    #[test]
    fn arbitrary_chunk_splits_yield_the_same_events(cuts in proptest::collection::vec(any::<usize>(), 0..12)) {
        let transcript = full_transcript();
        let bytes = transcript.as_bytes();
        let mut points: Vec<usize> = cuts.iter().map(|cut| cut % (bytes.len() + 1)).collect();
        points.sort_unstable();
        let mut chunks = Vec::new();
        let mut start = 0;
        for point in points {
            chunks.push(&bytes[start..point]);
            start = point;
        }
        chunks.push(&bytes[start..]);
        prop_assert_eq!(assemble_chunks(&chunks), assemble(&transcript));
    }
}

#[test]
fn a_call_cut_before_its_name_is_an_event_only_when_the_response_was_cut() {
    for (reason, cut) in [
        ("length", true),
        ("content_filter", true),
        ("tool_calls", false),
    ] {
        let stream = [
            data(&json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c"}]}}]})),
            data(&json!({"choices": [{"delta": {}, "finish_reason": reason}]})),
            "data: [DONE]\n\n".to_owned(),
        ]
        .concat();
        match assemble(&stream) {
            Ok(events) => assert!(cut && events.contains(&ModelEvent::ToolCallCut), "{reason}"),
            Err(kind) => assert!(!cut && kind == ErrorKind::InvalidResponse, "{reason}"),
        }
    }
}
