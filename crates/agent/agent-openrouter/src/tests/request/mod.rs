#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use super::*;
use crate::{
    DataCollection, FallbackPolicy, MaxPrice, ParameterPolicy, ProviderRoutingParts, Quantization,
    RetentionPolicy, RoutingSort, SortBy, SortPartition,
};

fn full_routing() -> ProviderRouting {
    ProviderRouting::try_new(ProviderRoutingParts {
        order: vec!["anthropic".to_owned(), "amazon-bedrock".to_owned()],
        only: vec!["anthropic".to_owned()],
        ignore: vec!["deepinfra/turbo".to_owned()],
        allow_fallbacks: FallbackPolicy::Deny,
        require_parameters: ParameterPolicy::Require,
        data_collection: DataCollection::Deny,
        zdr: RetentionPolicy::ZeroRetentionOnly,
        quantizations: vec![Quantization::Fp8, Quantization::Bf16],
        sort: Some(RoutingSort {
            by: SortBy::Throughput,
            partition: SortPartition::None,
        }),
        max_price: Some(
            MaxPrice::try_new(
                Some(PicoUsd::from_pico(3_000_000)),
                Some(PicoUsd::from_pico(15_500_000)),
            )
            .unwrap(),
        ),
        preferred_min_throughput: Some(50),
        preferred_max_latency_ms: Some(1500),
    })
    .unwrap()
}

#[test]
fn minimal_body_streams_and_omits_unset_settings() {
    let body = body_json(&config(), &chat(vec![user("hi")]));
    assert_eq!(
        body,
        r#"{"model":"anthropic/claude-sonnet-4.5","messages":[{"role":"user","content":"hi"}],"stream":true}"#
    );
}

#[test]
fn full_body_carries_fallbacks_routing_and_reasoning() {
    let config = config()
        .with_fallback_models(["openai/gpt-5", "google/gemini-2.5-pro"])
        .unwrap()
        .with_routing(full_routing())
        .with_reasoning(Reasoning::Effort(ReasoningEffort::XHigh))
        .with_reasoning_visibility(ReasoningVisibility::Hidden)
        .with_max_tokens(4096)
        .unwrap()
        .with_temperature(0.5)
        .unwrap();
    let body = body_json(&config, &chat(vec![user("hi")]));
    assert_eq!(
        body,
        concat!(
            r#"{"model":"anthropic/claude-sonnet-4.5","models":["openai/gpt-5","google/gemini-2.5-pro"],"#,
            r#""messages":[{"role":"user","content":"hi"}],"#,
            r#""provider":{"order":["anthropic","amazon-bedrock"],"only":["anthropic"],"#,
            r#""ignore":["deepinfra/turbo"],"allow_fallbacks":false,"require_parameters":true,"#,
            r#""data_collection":"deny","zdr":true,"quantizations":["fp8","bf16"],"#,
            r#""sort":{"by":"throughput","partition":"none"},"#,
            r#""max_price":{"prompt":3,"completion":15.5},"#,
            r#""preferred_min_throughput":50,"preferred_max_latency":1.5},"#,
            r#""reasoning":{"effort":"xhigh","exclude":true},"#,
            r#""max_tokens":4096,"temperature":0.5,"stream":true}"#
        )
    );
}

#[test]
fn reasoning_variants_map_to_the_reasoning_object() {
    let budget = NonZeroU32::new(2048).unwrap();
    let cases = [
        (Reasoning::Default, ReasoningVisibility::Shown, None),
        (
            Reasoning::Default,
            ReasoningVisibility::Hidden,
            Some(r#"{"exclude":true}"#),
        ),
        (
            Reasoning::Off,
            ReasoningVisibility::Hidden,
            Some(r#"{"effort":"none"}"#),
        ),
        (
            Reasoning::Budget(budget),
            ReasoningVisibility::Shown,
            Some(r#"{"max_tokens":2048}"#),
        ),
        (
            Reasoning::Budget(budget),
            ReasoningVisibility::Hidden,
            Some(r#"{"max_tokens":2048,"exclude":true}"#),
        ),
        (
            Reasoning::Effort(ReasoningEffort::Minimal),
            ReasoningVisibility::Shown,
            Some(r#"{"effort":"minimal"}"#),
        ),
    ];
    for (reasoning, visibility, expected) in cases {
        let config = config()
            .with_reasoning(reasoning)
            .with_reasoning_visibility(visibility);
        let body: Value =
            serde_json::from_str(&body_json(&config, &chat(vec![user("hi")]))).unwrap();
        let expected: Option<Value> = expected.map(|text| serde_json::from_str(text).unwrap());
        assert_eq!(body.get("reasoning"), expected.as_ref(), "{reasoning:?}");
    }
}

#[test]
fn sub_micro_prices_are_exact_decimals() {
    let routing = ProviderRouting::try_new(ProviderRoutingParts {
        max_price: Some(MaxPrice::try_new(Some(PicoUsd::from_pico(1)), None).unwrap()),
        ..ProviderRoutingParts::default()
    })
    .unwrap();
    let body = body_json(&config().with_routing(routing), &chat(vec![user("hi")]));
    assert!(
        body.contains(r#""provider":{"max_price":{"prompt":0.000001}}"#),
        "{body}"
    );
}

fn assistant(replay: Option<ReplayState>, thinking_only: bool) -> ChatMessage {
    let mut blocks = vec![ChatBlock {
        kind: BlockKind::Thinking,
        text: "hmm".to_owned(),
    }];
    if !thinking_only {
        blocks.push(ChatBlock {
            kind: BlockKind::Text,
            text: "Reading.".to_owned(),
        });
    }
    ChatMessage::Assistant {
        blocks,
        tool_calls: Vec::new(),
        replay,
    }
}

#[test]
fn replay_state_is_sent_back_verbatim_on_the_assistant_message() {
    let details =
        r#"[{"type":"reasoning.text","text":"I need the tool.","signature":"sig","index":0}]"#;
    let state = ReplayState::try_new(ReplayFormat::OpenRouterReasoningDetailsV1, details).unwrap();
    let call = ToolCallRequest::new(
        ProviderCallId::try_new("call_1").unwrap(),
        ToolName::try_new("read_file").unwrap(),
        ToolArgs::try_new("{}").unwrap(),
    );
    let messages = vec![
        user("go"),
        ChatMessage::Assistant {
            blocks: Vec::new(),
            tool_calls: vec![call],
            replay: Some(state),
        },
        ChatMessage::ToolResult {
            call_id: ProviderCallId::try_new("call_1").unwrap(),
            content: "data".to_owned(),
        },
    ];
    let body = body_json(&config(), &chat(messages));
    assert!(
        body.contains(concat!(
            r#"{"role":"assistant","content":"","tool_calls":[{"id":"call_1","type":"function","#,
            r#""function":{"name":"read_file","arguments":"{}"}}],"reasoning_details":"#,
            r#"[{"type":"reasoning.text","text":"I need the tool.","signature":"sig","index":0}]}"#
        )),
        "{body}"
    );
    assert!(body.contains(r#"{"role":"tool","content":"data","tool_call_id":"call_1"}"#));
}

#[test]
fn a_thinking_only_round_is_sent_only_with_its_replay_state() {
    let state =
        ReplayState::try_new(ReplayFormat::OpenRouterReasoningDetailsV1, r#"[{"a":1}]"#).unwrap();
    let with_state = body_json(
        &config(),
        &chat(vec![user("a"), assistant(Some(state), true), user("b")]),
    );
    assert!(
        with_state.contains(r#"{"role":"assistant","content":"","reasoning_details":[{"a":1}]}"#)
    );
    let without = body_json(
        &config(),
        &chat(vec![user("a"), assistant(None, true), user("b")]),
    );
    assert!(!without.contains("assistant"), "{without}");
}

#[test]
fn corrupt_replay_state_is_dropped_but_the_message_is_kept() {
    for json in ["{\"not\":\"an array\"}", "[unterminated"] {
        let state = ReplayState::try_new(ReplayFormat::OpenRouterReasoningDetailsV1, json).unwrap();
        let body = body_json(
            &config(),
            &chat(vec![user("a"), assistant(Some(state), false), user("b")]),
        );
        assert!(
            body.contains(r#"{"role":"assistant","content":"Reading."}"#),
            "{body}"
        );
        assert!(!body.contains("reasoning_details"));
    }
}

#[test]
fn invalid_tool_schema_is_an_invalid_request() {
    let tool = ToolDescriptor::try_new(
        ToolName::try_new("read_file").unwrap(),
        "reads",
        "{not json",
        agent::Effect::ReadWorkspace.into(),
        agent::ToolDeadlines::try_new(Duration::from_secs(1), Duration::from_secs(2)).unwrap(),
        agent::OutputKind::Text,
    )
    .unwrap();
    let request = ChatRequest::try_new(ChatRequestParts {
        call: ModelCallRef::new(TurnId::random().unwrap(), 1),
        system: None,
        messages: vec![user("hi")],
        tools: vec![tool],
    })
    .unwrap();
    let error = RequestBody::try_new(&config(), &request).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn config_rejects_invalid_values() {
    let invalid = |result: Result<OpenRouterConfig, Error>| {
        assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidConfig);
    };
    invalid(OpenRouterConfig::try_new("", MODEL));
    invalid(OpenRouterConfig::try_new("key with space", MODEL));
    invalid(OpenRouterConfig::try_new("k", ""));
    invalid(OpenRouterConfig::try_new("k", "a\nb"));
    invalid(OpenRouterConfig::try_new("k", "m".repeat(257)));
    for url in [
        "ftp://x",
        "http://u:p@x",
        "http://x/?q=1",
        "http://x/#f",
        "not a url",
    ] {
        invalid(config().with_base_url(url));
    }
    invalid(config().with_fallback_models([MODEL]));
    invalid(config().with_fallback_models(["a", "a"]));
    invalid(config().with_fallback_models([""]));
    invalid(config().with_fallback_models((0..9).map(|n| format!("m/{n}"))));
    invalid(config().with_max_tokens(0));
    invalid(config().with_temperature(2.5));
    invalid(config().with_temperature(f32::NAN));
    assert!(
        config()
            .with_fallback_models((0..8).map(|n| format!("m/{n}")))
            .is_ok()
    );
}

#[test]
fn routing_rejects_invalid_lists() {
    let invalid = |parts: ProviderRoutingParts| {
        assert_eq!(
            ProviderRouting::try_new(parts).unwrap_err().kind(),
            ErrorKind::InvalidConfig
        );
    };
    let slugs = |list: &[&str]| {
        list.iter()
            .map(|slug| (*slug).to_owned())
            .collect::<Vec<_>>()
    };
    invalid(ProviderRoutingParts {
        order: slugs(&["a", "a"]),
        ..ProviderRoutingParts::default()
    });
    invalid(ProviderRoutingParts {
        only: slugs(&["Anthropic"]),
        ..ProviderRoutingParts::default()
    });
    invalid(ProviderRoutingParts {
        ignore: vec![String::new()],
        ..ProviderRoutingParts::default()
    });
    invalid(ProviderRoutingParts {
        ignore: vec!["x".repeat(65)],
        ..ProviderRoutingParts::default()
    });
    invalid(ProviderRoutingParts {
        only: slugs(&["a", "b"]),
        ignore: slugs(&["b"]),
        ..ProviderRoutingParts::default()
    });
    invalid(ProviderRoutingParts {
        order: (0..17).map(|n| format!("p{n}")).collect(),
        ..ProviderRoutingParts::default()
    });
    invalid(ProviderRoutingParts {
        quantizations: vec![Quantization::Int4, Quantization::Int4],
        ..ProviderRoutingParts::default()
    });
    invalid(ProviderRoutingParts {
        preferred_min_throughput: Some(0),
        ..ProviderRoutingParts::default()
    });
    invalid(ProviderRoutingParts {
        preferred_max_latency_ms: Some(0),
        ..ProviderRoutingParts::default()
    });
    assert_eq!(
        MaxPrice::try_new(None, None).unwrap_err().kind(),
        ErrorKind::InvalidConfig
    );
    assert!(
        ProviderRouting::try_new(ProviderRoutingParts::default())
            .unwrap()
            .is_default()
    );
}

#[test]
fn config_debug_redacts_the_key() {
    let debug = format!(
        "{:?}",
        OpenRouterConfig::try_new("sk-or-secret", MODEL).unwrap()
    );
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("sk-or-secret"));
}

#[test]
fn the_room_for_a_reply_is_never_sent_as_a_limit() {
    let request = chat(vec![user("hello")]).with_output_room(agent::OutputRoom::new(200_000));
    assert!(!body_json(&config(), &request).contains("max_tokens"));
    let limited = config().with_max_tokens(4096).unwrap();
    assert!(body_json(&limited, &request).contains(r#""max_tokens":4096"#));
}
