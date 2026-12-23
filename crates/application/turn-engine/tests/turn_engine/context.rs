//! Pure context assembly: selection, budget, synthesized results, replay rules.

use std::collections::BTreeMap;

use agent::{ChatMessage, ModelCallRef, ProviderCaps, ReasoningReplay};
use hn_code_turn_engine::{
    AssembledContext, BlobTexts, ContextBudget, ContextInput, ErrorKind, UsageSample, assemble,
};
use proptest::prelude::*;
use session::{
    BranchTurn, BranchView,
    re_exports::{ToolStatus, TurnId},
};

use crate::fixtures::*;

const CAPS: ProviderCaps = ProviderCaps {
    tool_calls: true,
    thinking: true,
    reasoning_replay: ReasoningReplay::NotRequired,
    replay_format: None,
};

fn turn_id(n: u8) -> TurnId {
    TurnId::from_bytes([n; 16])
}

fn assemble_view(view: &BranchView, budget: ContextBudget, caps: ProviderCaps) -> AssembledContext {
    assemble(ContextInput {
        call: ModelCallRef::new(TURN, 1),
        view,
        system: None,
        tools: &[],
        caps,
        budget,
        blob_texts: &BlobTexts::new(),
        parents: &BTreeMap::new(),
    })
    .expect("assembles")
}

fn user_texts(context: &AssembledContext) -> Vec<String> {
    context
        .request
        .messages()
        .iter()
        .filter_map(|message| match message {
            ChatMessage::User { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn older(n: u8, body: &str) -> BranchTurn {
    let mut turn = user_turn(turn_id(n), body);
    turn.blocks.push(block(
        turn_id(n),
        1,
        0,
        event_records::BlockKind::Text,
        "answer",
    ));
    turn
}

#[test]
fn byte_budget_trims_oldest_turns_first_and_keeps_the_current_message() {
    let view = BranchView {
        turns: vec![
            older(1, &"a".repeat(100)),
            older(2, &"b".repeat(100)),
            older(3, &"c".repeat(100)),
            user_turn(TURN, "now"),
        ],
        truncated: false,
    };
    let context = assemble_view(
        &view,
        ContextBudget::new(opened("now").len() as u64 + 106 + 50),
        CAPS,
    );
    assert_eq!(
        user_texts(&context),
        [opened(&"c".repeat(100)), "now".to_owned()]
    );
    assert_eq!(context.turns, 2);
    assert!(context.trimmed);
}

#[test]
fn current_turn_is_kept_whole_even_over_budget() {
    let view = BranchView {
        turns: vec![older(1, "old"), user_turn(TURN, "the current message")],
        truncated: false,
    };
    let context = assemble_view(&view, ContextBudget::new(1), CAPS);
    assert_eq!(user_texts(&context), [opened("the current message")]);
    assert_eq!(context.turns, 1);
}

#[test]
fn interrupted_tool_calls_get_synthesized_results() {
    let mut old = user_turn(turn_id(1), "old");
    old.tool_calls
        .push(tool_record(turn_id(1), 1, 0, "c1", None));
    old.tool_calls.push(tool_record(
        turn_id(1),
        1,
        1,
        "c2",
        Some(ToolStatus::Interrupted),
    ));
    let mut current = user_turn(TURN, "now");
    current
        .tool_calls
        .push(tool_record(TURN, 1, 0, "c3", Some(ToolStatus::Cancelled)));
    let view = BranchView {
        turns: vec![old, current],
        truncated: false,
    };
    let context = assemble_view(&view, ContextBudget::default(), CAPS);
    let results: Vec<&str> = context
        .request
        .messages()
        .iter()
        .filter_map(|message| match message {
            ChatMessage::ToolResult { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 3);
    assert!(results[0].starts_with("tool call was interrupted"));
    assert!(results[1].starts_with("tool call was interrupted"));
    assert!(results[2].starts_with("tool call was cancelled"));
}

#[test]
fn thinking_is_replayed_only_when_the_provider_requires_it() {
    let mut current = user_turn(TURN, "now");
    current
        .blocks
        .push(block(TURN, 1, 0, event_records::BlockKind::Thinking, "hmm"));
    current
        .blocks
        .push(block(TURN, 1, 1, event_records::BlockKind::Text, "answer"));
    current
        .messages
        .push(message(TURN, session::MessageOrigin::Steer, 2, "more"));
    let view = BranchView {
        turns: vec![current],
        truncated: false,
    };
    let count = |caps| {
        let context = assemble_view(&view, ContextBudget::default(), caps);
        match &context.request.messages()[1] {
            ChatMessage::Assistant { blocks, .. } => blocks.len(),
            other => panic!("assistant expected, got {other:?}"),
        }
    };
    assert_eq!(count(CAPS), 1);
    assert_eq!(
        count(ProviderCaps {
            reasoning_replay: ReasoningReplay::Required,
            ..CAPS
        }),
        2
    );
}

#[test]
fn view_not_ending_with_the_current_turn_is_corrupt() {
    let view = BranchView {
        turns: vec![user_turn(TURN, "now"), older(1, "after")],
        truncated: false,
    };
    let error = assemble(ContextInput {
        call: ModelCallRef::new(TURN, 1),
        view: &view,
        system: None,
        tools: &[],
        caps: CAPS,
        budget: ContextBudget::default(),
        blob_texts: &BlobTexts::new(),
        parents: &BTreeMap::new(),
    })
    .expect_err("corrupt view");
    assert_eq!(error.kind(), ErrorKind::CorruptView { field: "turns" });
}

#[test]
fn token_limit_with_a_usage_sample_lowers_the_byte_budget() {
    let budget = ContextBudget::new(10_000).with_max_input_tokens(100);
    assert_eq!(budget.effective_bytes(), 10_000, "no sample yet");
    let sampled = budget.with_sample(UsageSample {
        context_bytes: 400,
        input_tokens: 100,
    });
    assert_eq!(sampled.effective_bytes(), 400);
    let empty = budget.with_sample(UsageSample {
        context_bytes: 400,
        input_tokens: 0,
    });
    assert_eq!(empty.effective_bytes(), 10_000);
}

proptest! {
    #[test]
    fn selection_is_the_newest_suffix_within_budget(
        sizes in proptest::collection::vec(1_usize..300, 0..12),
        limit in 0_u64..3000,
    ) {
        let mut turns: Vec<BranchTurn> = sizes
            .iter()
            .enumerate()
            .map(|(index, size)| user_turn(turn_id(index as u8 + 10), &"x".repeat(*size)))
            .collect();
        turns.push(user_turn(TURN, "now"));
        let view = BranchView { turns, truncated: false };
        let context = assemble_view(&view, ContextBudget::new(limit), CAPS);
        let kept = context.turns as usize - 1;
        let expected: Vec<String> = sizes[sizes.len() - kept..]
            .iter()
            .map(|size| "x".repeat(*size))
            .chain(std::iter::once("now".to_owned()))
            .enumerate()
            .map(|(index, text)| if index == 0 { opened(&text) } else { text })
            .collect();
        prop_assert_eq!(user_texts(&context), expected);
        let used = context.request.input_bytes() as u64;
        prop_assert!(used <= limit || kept == 0);
        if kept < sizes.len() {
            prop_assert!(used + sizes[sizes.len() - kept - 1] as u64 > limit);
            prop_assert!(context.trimmed);
        }
    }
}
