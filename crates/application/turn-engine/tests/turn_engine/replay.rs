//! Served route, replay state and cost of a round, and replay into later requests.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use agent::{
    ChatMessage, FinishReason, ModelCallRef, ModelEvent, ProviderCaps, ReasoningReplay,
    ReplayFormat, ReplayState, ServedModel, ServedProvider, TokenUsage, re_exports::PicoUsd,
};
use hn_code_turn_engine::{
    BlobTexts, ContextBudget, ContextInput, ErrorKind, Outcome, TurnFact, assemble, usage_to_record,
};
use session::{
    BranchView, RoundRecord,
    re_exports::{
        BlobDigest, BlobRef, BoundedText, FailureClass, MediaType, ModelCallStatus,
        REPLAY_MEDIA_TYPE, ReplayBody, ReplayContent,
    },
};

use crate::{deadlines::class, fixtures::*};

const FORMAT: ReplayFormat = ReplayFormat::OpenRouterReasoningDetailsV1;
const DETAILS: &str = r#"[{"type":"reasoning.encrypted","data":"abc","index":0}]"#;

const REPLAY_CAPS: ProviderCaps = ProviderCaps {
    tool_calls: true,
    thinking: true,
    reasoning_replay: ReasoningReplay::NotRequired,
    replay_format: Some(FORMAT),
};

fn served(model: &str, provider: Option<&str>) -> Step {
    Step::Event(ModelEvent::Served {
        model: ServedModel::try_new(model).expect("valid model"),
        provider: provider.map(|name| ServedProvider::try_new(name).expect("valid provider")),
    })
}

fn replay(json: &str) -> Step {
    Step::Event(ModelEvent::ReplayState(state(json)))
}

fn state(json: &str) -> ReplayState {
    ReplayState::try_new(FORMAT, json).expect("valid replay state")
}

fn costed_usage() -> Step {
    Step::Event(ModelEvent::Usage(TokenUsage {
        input: 10,
        output: 5,
        cost: Some(PicoUsd::from_pico(4_200)),
        upstream_cost: Some(PicoUsd::from_pico(1_000)),
        ..TokenUsage::default()
    }))
}

fn replay_provider(scripts: Vec<Vec<Step>>) -> FakeProvider {
    let mut provider = FakeProvider::new(scripts);
    provider.caps = REPLAY_CAPS;
    provider
}

fn replay_tool_round(json: &str) -> Vec<Step> {
    let mut steps = vec![served("anthropic/claude", Some("Anthropic")), replay(json)];
    steps.extend(script_steps("c1", &[("read", "{}")]));
    steps.push(costed_usage());
    steps.push(finish(FinishReason::ToolUse));
    steps
}

fn read_tool() -> Arc<FakeTool> {
    Arc::new(FakeTool::new(
        "read",
        read_effects(),
        Duration::from_secs(5),
        Behavior::Reply("contents"),
    ))
}

fn completed_rounds(port: &FakePort) -> Vec<TurnFact> {
    port.facts()
        .into_iter()
        .filter(|fact| matches!(fact, TurnFact::RoundCompleted { .. }))
        .collect()
}

fn assistant_replays(request: &agent::ChatRequest) -> Vec<Option<ReplayState>> {
    request
        .messages()
        .iter()
        .filter_map(|message| match message {
            ChatMessage::Assistant { replay, .. } => Some(replay.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn usage_conversion_keeps_cost_and_upstream_cost() {
    let usage = usage_to_record(TokenUsage {
        input: 3,
        cost: Some(PicoUsd::from_pico(7)),
        upstream_cost: None,
        ..TokenUsage::default()
    });
    assert_eq!(usage.input, 3);
    assert_eq!(usage.cost, Some(PicoUsd::from_pico(7)));
    assert_eq!(usage.upstream_cost, None);
}

#[tokio::test(start_paused = true)]
async fn a_round_records_its_served_route_replay_state_and_cost() {
    let provider = replay_provider(vec![replay_tool_round(DETAILS), text_round("done")]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, vec![read_tool()], &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let rounds = completed_rounds(&port);
    let TurnFact::RoundCompleted {
        status,
        usage,
        served_model,
        served_provider,
        replay,
        ..
    } = &rounds[0]
    else {
        unreachable!()
    };
    assert_eq!(*status, ModelCallStatus::Ok);
    assert_eq!(usage.cost, Some(PicoUsd::from_pico(4_200)));
    assert_eq!(usage.upstream_cost, Some(PicoUsd::from_pico(1_000)));
    assert_eq!(
        served_model.as_ref().map(ServedModel::as_str),
        Some("anthropic/claude")
    );
    assert_eq!(
        served_provider.as_ref().map(ServedProvider::as_str),
        Some("Anthropic")
    );
    assert_eq!(replay.as_ref(), Some(&state(DETAILS)));
    let TurnFact::RoundCompleted {
        served_model,
        replay,
        ..
    } = &rounds[1]
    else {
        unreachable!()
    };
    assert!(served_model.is_none() && replay.is_none());
}

#[tokio::test(start_paused = true)]
async fn replay_state_reaches_the_next_rounds_request_verbatim() {
    let provider = replay_provider(vec![replay_tool_round(DETAILS), text_round("done")]);
    let port = FakePort::new("hi");
    run_default(&provider, vec![read_tool()], &port).await;
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    assert!(assistant_replays(&requests[0]).is_empty());
    assert_eq!(assistant_replays(&requests[1]), [Some(state(DETAILS))]);
}

#[tokio::test(start_paused = true)]
async fn a_provider_without_the_stored_format_gets_no_replay_back() {
    let older = session::re_exports::TurnId::from_bytes([3; 16]);
    let port = FakePort::new("hi");
    port.edit(|state| {
        let mut turn = user_turn(older, "old");
        turn.blocks
            .push(block(older, 1, 0, event_records::BlockKind::Text, "answer"));
        turn.rounds.push(RoundRecord {
            finish_reason: None,
            intent_count: 0,
            admission: None,
            round: 1,
            replay: Some(inline_replay(FORMAT.as_str(), DETAILS)),
        });
        state.older.push(turn);
    });
    let provider = FakeProvider::new(vec![text_round("done")]);
    run_default(&provider, Vec::new(), &port).await;
    assert_eq!(assistant_replays(&provider.requests()[0]), [None]);
}

#[tokio::test(start_paused = true)]
async fn duplicate_or_late_served_and_replay_events_fail_the_round() {
    let scripts = [
        vec![served("a", None), served("b", None)],
        vec![replay(DETAILS), replay(DETAILS)],
        vec![costed_usage(), served("a", None)],
        vec![costed_usage(), replay(DETAILS)],
        vec![costed_usage(), costed_usage()],
    ];
    for mut steps in scripts {
        steps.push(finish(FinishReason::EndTurn));
        let provider = replay_provider(vec![steps]);
        let port = FakePort::new("hi");
        let report = run_default(&provider, Vec::new(), &port).await;
        assert_eq!(class(&report), FailureClass::ProviderInvalidResponse);
        let rounds = completed_rounds(&port);
        assert!(matches!(
            rounds.as_slice(),
            [TurnFact::RoundCompleted {
                status: ModelCallStatus::Error,
                replay: None,
                ..
            }]
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn replay_state_in_an_undeclared_format_fails_the_round() {
    let provider = FakeProvider::new(vec![vec![replay(DETAILS), finish(FinishReason::EndTurn)]]);
    let report = run_default(&provider, Vec::new(), &FakePort::new("hi")).await;
    assert_eq!(class(&report), FailureClass::ProviderInvalidResponse);
}

#[tokio::test(start_paused = true)]
async fn a_failed_round_keeps_its_served_route_but_no_replay_state() {
    let provider = replay_provider(vec![vec![
        served("fallback/model", None),
        replay(DETAILS),
        Step::Fail(agent::ErrorKind::Billing),
    ]]);
    let port = FakePort::new("hi");
    let report = run_default(&provider, Vec::new(), &port).await;
    assert_eq!(class(&report), FailureClass::ProviderBilling);
    let rounds = completed_rounds(&port);
    let [
        TurnFact::RoundCompleted {
            served_model,
            replay,
            ..
        },
    ] = rounds.as_slice()
    else {
        panic!("one failed round, got {rounds:?}")
    };
    assert_eq!(
        served_model.as_ref().map(ServedModel::as_str),
        Some("fallback/model")
    );
    assert!(replay.is_none());
}

fn inline_replay(format: &str, json: &str) -> ReplayContent {
    ReplayContent {
        format: BoundedText::new(format).expect("fits"),
        body: ReplayBody::Inline(BoundedText::new(json).expect("fits")),
    }
}

fn blob_replay(json: &str) -> (BlobRef, ReplayContent) {
    let blob = BlobRef {
        digest: BlobDigest::of(json.as_bytes()),
        size: json.len() as u64,
        media_type: MediaType::new(REPLAY_MEDIA_TYPE).expect("media type"),
    };
    let content = ReplayContent {
        format: BoundedText::new(FORMAT.as_str()).expect("fits"),
        body: ReplayBody::Blob(blob.clone()),
    };
    (blob, content)
}

/// The current turn after one tool round whose stored replay is `replay`.
fn view_with(replay: ReplayContent) -> BranchView {
    let mut turn = user_turn(TURN, "hi");
    turn.tool_calls.push(tool_record(
        TURN,
        1,
        0,
        "c1",
        Some(session::re_exports::ToolStatus::Ok),
    ));
    turn.rounds.push(RoundRecord {
        finish_reason: None,
        intent_count: 0,
        admission: None,
        round: 1,
        replay: Some(replay),
    });
    BranchView {
        turns: vec![turn],
        truncated: false,
    }
}

fn assembled_replays(
    view: &BranchView,
    caps: ProviderCaps,
    texts: &BlobTexts,
) -> Vec<Option<ReplayState>> {
    let context = assemble(ContextInput {
        call: ModelCallRef::new(TURN, 2),
        view,
        system: None,
        tools: &[],
        caps,
        budget: ContextBudget::default(),
        blob_texts: texts,
        parents: &BTreeMap::new(),
    })
    .expect("assembles");
    assistant_replays(&context.request)
}

#[test]
fn a_stored_replay_of_another_format_is_left_out() {
    let view = view_with(inline_replay("other.format.v1", DETAILS));
    assert_eq!(
        assembled_replays(&view, REPLAY_CAPS, &BlobTexts::new()),
        [None]
    );
    let view = view_with(inline_replay(FORMAT.as_str(), DETAILS));
    assert_eq!(
        assembled_replays(&view, REPLAY_CAPS, &BlobTexts::new()),
        [Some(state(DETAILS))]
    );
}

#[test]
fn replay_bytes_count_toward_the_request_size() {
    let view = view_with(inline_replay(FORMAT.as_str(), DETAILS));
    let size = |caps| {
        assemble(ContextInput {
            call: ModelCallRef::new(TURN, 2),
            view: &view,
            system: None,
            tools: &[],
            caps,
            budget: ContextBudget::default(),
            blob_texts: &BlobTexts::new(),
            parents: &BTreeMap::new(),
        })
        .expect("assembles")
        .request
        .input_bytes()
    };
    let mut without = REPLAY_CAPS;
    without.replay_format = None;
    assert_eq!(size(REPLAY_CAPS), size(without) + DETAILS.len());
}

#[test]
fn a_blob_replay_needs_its_whole_text() {
    let (blob, content) = blob_replay(DETAILS);
    let view = view_with(content);
    // Without it the step is plain text, so no assistant message is left.
    assert!(assembled_replays(&view, REPLAY_CAPS, &BlobTexts::new()).is_empty());
    let mut partial = BlobTexts::new();
    partial.insert(blob.digest, "[{".to_owned(), false);
    assert!(assembled_replays(&view, REPLAY_CAPS, &partial).is_empty());
    let mut whole = BlobTexts::new();
    whole.insert(blob.digest, DETAILS.to_owned(), true);
    assert_eq!(
        assembled_replays(&view, REPLAY_CAPS, &whole),
        [Some(state(DETAILS))]
    );
}

#[test]
fn an_unusable_stored_replay_is_a_corrupt_view() {
    let (blob, content) = blob_replay(DETAILS);
    let view = view_with(content);
    let mut empty = BlobTexts::new();
    empty.insert(blob.digest, String::new(), true);
    let error = assemble(ContextInput {
        call: ModelCallRef::new(TURN, 2),
        view: &view,
        system: None,
        tools: &[],
        caps: REPLAY_CAPS,
        budget: ContextBudget::default(),
        blob_texts: &empty,
        parents: &BTreeMap::new(),
    })
    .expect_err("an empty replay is unusable");
    assert_eq!(error.kind(), ErrorKind::CorruptView { field: "replay" });
}

/// A port whose current turn holds a finished tool round with a blob replay.
fn blob_replay_port(json: &str, stored: bool) -> FakePort {
    let port = FakePort::new("hi");
    let (blob, content) = blob_replay(json);
    port.edit(|state| {
        let current = state.current.as_mut().expect("current turn");
        current.tool_calls.push(tool_record(
            TURN,
            1,
            0,
            "c1",
            Some(session::re_exports::ToolStatus::Ok),
        ));
        current.rounds.push(RoundRecord {
            finish_reason: None,
            intent_count: 0,
            admission: None,
            round: 1,
            replay: Some(content),
        });
        if stored {
            state.blobs.push((blob.digest, json.as_bytes().to_vec()));
        }
    });
    port
}

#[tokio::test(start_paused = true)]
async fn a_blob_replay_is_loaded_whole_for_the_request() {
    let json = format!(
        r#"[{{"type":"reasoning.text","text":"{}"}}]"#,
        "x".repeat(20_000)
    );
    let port = blob_replay_port(&json, true);
    let provider = replay_provider(vec![text_round("done")]);
    run_default(&provider, Vec::new(), &port).await;
    assert_eq!(
        assistant_replays(&provider.requests()[0]),
        [Some(state(&json))]
    );
    assert_eq!(port.state.lock().expect("lock").blob_reads, [json.len()]);
}

#[tokio::test(start_paused = true)]
async fn a_blob_replay_ignores_the_budget_and_an_unreadable_one_becomes_text() {
    let json = format!(
        r#"[{{"type":"reasoning.text","text":"{}"}}]"#,
        "x".repeat(20_000)
    );
    let port = blob_replay_port(&json, true);
    let provider = replay_provider(vec![text_round("done")]);
    let mut spec = spec(session::re_exports::Mode::Agent, Default::default());
    spec.budget = ContextBudget::new(10_000);
    run(
        &provider,
        Vec::new(),
        &port,
        spec,
        agent::re_exports::CancellationToken::new(),
    )
    .await;
    assert_eq!(
        assistant_replays(&provider.requests()[0]),
        [Some(state(&json))]
    );

    let port = blob_replay_port(&json, false);
    let provider = replay_provider(vec![text_round("done")]);
    run_default(&provider, Vec::new(), &port).await;
    let request = &provider.requests()[0];
    assert!(assistant_replays(request).is_empty());
    let last = request.messages().last();
    assert!(matches!(last, Some(ChatMessage::User { text }) if text.contains("\nResult 1: ok")));
}

/// A provider could reject state that comes back without the exact script it belongs to.
#[test]
fn a_replay_state_goes_back_only_with_its_whole_script() {
    let args = format!(r#"{{"code":"{}"}}"#, "x".repeat(20_000));
    let digest = BlobDigest::of(args.as_bytes());
    let mut view = view_with(inline_replay(FORMAT.as_str(), DETAILS));
    view.turns[0].tool_calls[0].args = session::re_exports::ArgsContent::Blob {
        blob: BlobRef {
            digest,
            size: args.len() as u64,
            media_type: MediaType::new("application/json").expect("media type"),
        },
        preview: BoundedText::truncated(&args),
    };
    let mut cut = BlobTexts::new();
    cut.insert(digest, args.chars().take(100).collect(), false);
    for texts in [BlobTexts::new(), cut] {
        // The step is plain text then.
        assert!(assembled_replays(&view, REPLAY_CAPS, &texts).is_empty());
    }
    let mut whole = BlobTexts::new();
    whole.insert(digest, args, true);
    assert_eq!(
        assembled_replays(&view, REPLAY_CAPS, &whole),
        [Some(state(DETAILS))]
    );
}
