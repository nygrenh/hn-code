//! Replies cut at an output limit or by a content filter, and the room a reply gets.

use agent::{
    ChatMessage, ChatRequest, ChatRequestParts, FinishReason, ModelCallRef, ModelEvent, OutputRoom,
    TokenUsage,
};
use hn_code_turn_engine::{
    ContextBudget, Outcome, TurnConfig, TurnFact, TurnReport, UsageSample, WindowSource,
};
use runtime_base::CancellationToken;
use session::re_exports::{Mode, OutputLimit, ReplyCut};

use crate::fixtures::{
    FakePort, FakeProvider, Step, TURN, delta, finish, run, spec, start, tool_round,
};

const WINDOW: u64 = 262_144;

fn used(input: u64, output: u64, reasoning: u64) -> Step {
    Step::Event(ModelEvent::Usage(TokenUsage {
        input,
        output,
        reasoning,
        ..TokenUsage::default()
    }))
}

fn thinking(text: &str) -> Vec<Step> {
    let index = agent::BlockIndex::new(0);
    vec![
        Step::Event(ModelEvent::BlockStart {
            index,
            kind: agent::BlockKind::Thinking,
        }),
        Step::Event(ModelEvent::ThinkingDelta {
            index,
            text: text.to_owned(),
        }),
    ]
}

/// A budget like the master's for a known window without a configured output limit.
fn windowed() -> ContextBudget {
    let input = WINDOW - 32_768;
    ContextBudget::of_window(WINDOW, WindowSource::User, input)
}

async fn run_with(
    steps: Vec<Vec<Step>>,
    budget: ContextBudget,
) -> (TurnReport, FakePort, FakeProvider) {
    let provider = FakeProvider::new(steps);
    let port = FakePort::new("hi");
    let mut spec = spec(Mode::Agent, TurnConfig::default());
    spec.budget = budget;
    let report = run(&provider, Vec::new(), &port, spec, CancellationToken::new()).await;
    (report, port, provider)
}

fn cut(report: &TurnReport) -> ReplyCut {
    match report.outcome {
        Outcome::CutOff { cut } => cut,
        ref other => panic!("expected a cut reply, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_reply_of_only_reasoning_ends_cut_off_after_one_call() {
    let steps = [
        thinking("hmm"),
        vec![used(1_000, 8_192, 8_192), finish(FinishReason::MaxTokens)],
    ]
    .concat();
    let (report, port, provider) = run_with(vec![steps], windowed()).await;
    assert_eq!(
        cut(&report),
        ReplyCut::OutputLimit {
            output_tokens: 8_192,
            reasoning_tokens: 8_192,
            limit: OutputLimit::Provider,
        }
    );
    assert_eq!(provider.requests().len(), 1, "nothing is retried");
    let kept =
        |fact: &TurnFact| matches!(fact, TurnFact::BlockCompleted { text, .. } if text == "hmm");
    assert!(port.facts().iter().any(kept));
}

#[tokio::test(start_paused = true)]
async fn partial_text_is_kept_when_a_reply_is_cut() {
    for (reason, filtered) in [
        (FinishReason::MaxTokens, false),
        (FinishReason::ContentFilter, true),
    ] {
        let steps = vec![
            start(0),
            delta(0, "half an ans"),
            used(10, 100, 0),
            finish(reason),
        ];
        let (report, port, _provider) = run_with(vec![steps], ContextBudget::default()).await;
        assert_eq!(cut(&report) == ReplyCut::ContentFilter, filtered);
        let kept = |fact: &TurnFact| matches!(fact, TurnFact::BlockCompleted { text, .. } if text == "half an ans");
        assert!(port.facts().iter().any(kept));
    }
}

#[tokio::test(start_paused = true)]
async fn whole_replies_still_complete() {
    for reason in [FinishReason::EndTurn, FinishReason::Other] {
        let steps = vec![start(0), delta(0, "done"), used(10, 5, 0), finish(reason)];
        let (report, ..) = run_with(vec![steps], windowed()).await;
        assert!(matches!(report.outcome, Outcome::Completed { .. }));
    }
}

#[tokio::test(start_paused = true)]
async fn a_cut_names_whose_limit_was_reached() {
    let profile = windowed().with_reply_limit(4_096);
    let unknown_window = ContextBudget::default();
    for (budget, input, output, limit) in [
        (
            profile,
            1_000,
            4_096,
            OutputLimit::Profile { tokens: 4_096 },
        ),
        (profile, 1_000, 2_048, OutputLimit::Provider),
        (
            unknown_window.with_reply_limit(4_096),
            1_000,
            4_096,
            OutputLimit::Profile { tokens: 4_096 },
        ),
        (unknown_window, 1_000, 8_192, OutputLimit::Provider),
        (
            windowed(),
            200_000,
            62_144,
            OutputLimit::ContextWindow { tokens: WINDOW },
        ),
        (windowed(), 0, 0, OutputLimit::Unknown),
    ] {
        let steps = vec![used(input, output, 0), finish(FinishReason::MaxTokens)];
        let (report, ..) = run_with(vec![steps], budget).await;
        let ReplyCut::OutputLimit { limit: reached, .. } = cut(&report) else {
            panic!("an output limit");
        };
        assert_eq!(reached, limit, "input {input} output {output}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_reply_that_used_its_whole_room_filled_the_window() {
    let quiet = vec![start(0), delta(0, "x"), finish(FinishReason::EndTurn)];
    let (_, _, provider) = run_with(vec![quiet], windowed()).await;
    let room = provider.requests()[0]
        .output_room()
        .expect("a known window");
    let steps = vec![
        used(100, u64::from(room.get()), 0),
        finish(FinishReason::MaxTokens),
    ];
    let (report, ..) = run_with(vec![steps], windowed()).await;
    assert!(matches!(
        cut(&report),
        ReplyCut::OutputLimit {
            limit: OutputLimit::ContextWindow { .. },
            ..
        }
    ));
}

#[tokio::test(start_paused = true)]
async fn later_rounds_measure_the_room_from_reported_usage() {
    let mut first = tool_round("c1", "read");
    let last = first.pop().expect("a finish");
    first.extend([used(100_000, 50, 0), last]);
    let second = vec![start(0), delta(0, "ok"), finish(FinishReason::EndTurn)];
    let provider = FakeProvider::new(vec![first, second]);
    let mut spec = spec(Mode::Agent, TurnConfig::default());
    spec.budget = windowed();
    // About what 100,000 tokens take.
    spec.system = Some("p".repeat(300_000));
    let port = FakePort::new("hi");
    run(&provider, Vec::new(), &port, spec, CancellationToken::new()).await;
    let rooms: Vec<u32> = provider
        .requests()
        .iter()
        .map(|request| request.output_room().expect("a room").get())
        .collect();
    assert!(rooms[0] > 90_000, "{rooms:?}");
    assert!((140_000..=162_144).contains(&rooms[1]), "{rooms:?}");
}

fn request(bytes: usize) -> ChatRequest {
    ChatRequest::try_new(ChatRequestParts {
        call: ModelCallRef::new(TURN, 1),
        system: None,
        messages: vec![ChatMessage::User {
            text: "x".repeat(bytes),
        }],
        tools: Vec::new(),
    })
    .expect("valid request")
}

fn room(budget: ContextBudget, bytes: usize) -> Option<u32> {
    budget.output_room(&request(bytes)).map(OutputRoom::get)
}

#[test]
fn an_unknown_window_gives_no_room() {
    assert_eq!(room(ContextBudget::default(), 100), None);
    assert_eq!(
        room(ContextBudget::assumed(1_000).with_reply_limit(5), 100),
        None
    );
}

#[test]
fn an_unmeasured_prompt_is_estimated_high_and_leaves_the_kept_share() {
    // 200,000 bytes at two per token, one message, and a margin of 1/32.
    assert_eq!(
        room(windowed(), 200_000),
        Some(262_144 - 100_000 - 16 - 8_192)
    );
    assert_eq!(room(windowed(), 600_000), Some(32_768));
}

#[test]
fn a_nearly_full_window_names_no_room() {
    let full = windowed().with_sample(UsageSample {
        context_bytes: 700_000,
        input_tokens: 253_500,
    });
    assert_eq!(room(full, 700_000), None);
    // Larger than the budget allows, so no share was kept free.
    assert_eq!(room(windowed(), 800_000), None);
}

#[test]
fn text_added_since_the_measured_request_is_counted_high() {
    let sampled = windowed().with_sample(UsageSample {
        context_bytes: 300_000,
        input_tokens: 100_000,
    });
    assert_eq!(room(sampled, 300_000), Some(262_144 - 100_000 - 8_192));
    assert_eq!(room(sampled, 320_000), Some(262_144 - 110_000 - 8_192));
}
