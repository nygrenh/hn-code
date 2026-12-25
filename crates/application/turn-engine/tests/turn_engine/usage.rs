//! How full the window is, and when a summary is due.

use std::{sync::Arc, time::Duration};

use hn_code_turn_engine::{
    ASSUMED_BYTES_PER_TOKEN, ContextBudget, ContextUsage, ContextWindow, ErrorKind, RequestModel,
    RequestSetup, SummaryHold, TokenBasis, TurnConfig, UsageLevel, WindowSource, measure,
    measure_next,
};
use proptest::prelude::*;
use runtime_base::CancellationToken;
use session::{
    AutoHold, BranchTurn, FailedAttempt, RootText, RootView, RoundRecord, RoundUsage,
    re_exports::{
        BlobDigest, BlobRef, BoundedText, Content, ContextRootId, FinishReason, MediaType, Mode,
        ProfileId, Usage,
    },
};

use crate::fixtures::*;

const TEXT: event_records::BlockKind = event_records::BlockKind::Text;

/// The budget the master makes for a window and its input limit.
fn windowed(window: u64, input: u64) -> ContextBudget {
    ContextBudget::of_window(window, WindowSource::Catalogue, input)
}

fn usage_of(assembly: &Assembly) -> ContextUsage {
    let usage = measure(&assembly.input()).expect("measures");
    if let Ok(context) = assembly.assemble(1) {
        assert_eq!(context.usage, usage, "both count the same request");
    }
    usage
}

/// A turn of whole rounds, with sizes in assumed tokens.
fn rounds(message: usize, rounds: usize, each: usize) -> BranchTurn {
    let bytes = |tokens: usize| "x".repeat(tokens * ASSUMED_BYTES_PER_TOKEN as usize);
    let text = "x".repeat(message * ASSUMED_BYTES_PER_TOKEN as usize - opened("").len());
    let mut turn = user_turn(TURN, &text);
    for round in 1..=rounds as u32 {
        turn.blocks.push(block(TURN, round, 0, TEXT, &bytes(each)));
    }
    turn
}

/// The worked numbers of the design: 3k tokens of prompt, 100 of message, 1.4k per round.
fn worked(window: u64, reply: u64, count: usize) -> ContextUsage {
    let mut assembly = Assembly::of(vec![rounds(100, count, 1_400)]);
    assembly.system = Some("p".repeat(9_000));
    assembly.budget = windowed(window, window - reply);
    let usage = usage_of(&assembly);
    assert_eq!(usage.used.tokens, 3_100 + 1_400 * count as u64);
    usage
}

#[test]
fn the_worked_numbers_hold() {
    // Window, reply limit, reserve, trigger once it is due, rounds until then, level.
    for (window, reply, reserve, trigger, due, level) in [
        (8_192, 0, 2_048, 6_144, 4, UsageLevel::Due),
        (8_192, 2_048, 2_048, 6_144, 3, UsageLevel::Full),
        (32_768, 4_096, 3_584, 25_088, 16, UsageLevel::Due),
    ] {
        let usage = worked(window, reply, due);
        assert_eq!(usage.reply_reserve, reply);
        assert_eq!(usage.summary_reserve, reserve);
        assert_eq!((usage.summary_at, usage.level), (trigger, level));
        assert!(usage.summary_due());
        let before = worked(window, reply, due - 1);
        assert!(!before.summary_due(), "{window}: {before:?}");
        assert_eq!(before.level, UsageLevel::Near);
    }
    // Over the reserve already, but a summary would free just less than that.
    let tight = worked(8_192, 0, 3);
    assert!(tight.used.tokens > 6_144);
    assert_eq!(tight.summary_at, 8_192);
    assert_eq!(worked(32_768, 4_096, 2).level, UsageLevel::Plenty);
}

#[test]
fn every_hold_moves_only_the_trigger() {
    let mut assembly = Assembly::of(vec![rounds(100, 17, 1_400)]);
    assembly.budget = windowed(32_768, 28_672);
    let mut held = |hold| {
        assembly.hold = hold;
        usage_of(&assembly)
    };
    let free = held(SummaryHold::None);
    assert_eq!((free.summary_at, free.level), (25_088, UsageLevel::Near));
    for (hold, at) in [
        (SummaryHold::UntilFull, 28_672),
        (SummaryHold::Until(26_000), 26_000),
        (SummaryHold::Until(10), 25_088),
        (SummaryHold::Until(u64::MAX), 28_672),
    ] {
        let usage = held(hold);
        assert_eq!((usage.summary_at, usage.hold), (at, hold));
        assert_eq!(usage.until_summary, at - usage.used.tokens);
        let same = ContextUsage {
            hold: free.hold,
            summary_at: free.summary_at,
            until_summary: free.until_summary,
            level: free.level,
            ..usage
        };
        assert_eq!(same, free);
    }
}

#[tokio::test]
async fn an_undone_or_failed_summary_holds_the_next_one_off() {
    let budget = windowed(32_768, 28_672);
    let tools = composition(Vec::new());
    let setup = RequestSetup::new(None, &tools, FakeProvider::new(Vec::new()).caps, budget);
    let port = FakePort::new("hi");
    let hold = async |model: &str| {
        let model = RequestModel {
            model: BoundedText::new(model).expect("fits"),
            ..RequestModel::from(&turn_record(TURN))
        };
        let measured = measure_next(&port, &setup, &model).await;
        measured.expect("measures").usage.hold
    };
    assert_eq!(hold("fake-model").await, SummaryHold::None);
    port.edit(|state| {
        state.failed_summary = Some(FailedAttempt {
            profile_id: PROFILE,
            model: turn_record(TURN).model,
            tokens: 25_500,
        });
    });
    // Half of the reserve of 3 584 more.
    assert_eq!(hold("fake-model").await, SummaryHold::Until(27_292));
    assert_eq!(hold("other").await, SummaryHold::None, "another writer");
    port.edit(|state| {
        let turn = state.current.as_mut().expect("a turn");
        turn.turn.exit.hold = AutoHold::UntilFull;
    });
    assert_eq!(hold("fake-model").await, SummaryHold::UntilFull);
}

#[test]
fn a_refused_request_lowers_the_limit_until_a_later_one_is_answered() {
    let mut assembly = Assembly::of(vec![rounds(100, 10, 1_400)]);
    assembly.budget = windowed(32_768, 28_672);
    let free = usage_of(&assembly);
    assert_eq!((free.input_limit, free.level), (28_672, UsageLevel::Plenty));
    let bytes = free.used.tokens * ASSUMED_BYTES_PER_TOKEN;
    let turn = &mut assembly.view.turns[0];
    turn.rounds.push(refused_round(11, bytes));
    let refused = usage_of(&assembly);
    assert_eq!(refused.input_limit, free.used.tokens);
    assert_eq!(refused.level, UsageLevel::Due);
    assert_eq!(refused.reply_reserve, free.reply_reserve);
    assembly.model.model = BoundedText::new("other").expect("fits");
    assert_eq!(usage_of(&assembly).input_limit, 28_672, "only this model");
    assembly.model = RequestModel::from(&turn_record(TURN));
    let turn = &mut assembly.view.turns[0];
    turn.rounds.push(RoundRecord {
        finish_reason: Some(FinishReason::EndTurn),
        error_class: None,
        ..refused_round(12, bytes)
    });
    assert_eq!(usage_of(&assembly).input_limit, 28_672);
}

#[test]
fn an_unknown_window_is_assumed_and_says_so() {
    let mut assembly = Assembly::of(vec![rounds(100, 1, 1_000)]);
    assembly.budget = ContextBudget::assumed(10_000).with_reply_limit(9);
    let usage = usage_of(&assembly);
    assert_eq!(usage.window, ContextWindow::Unknown { assumed: 10_000 });
    assert_eq!(usage.reply_reserve, 0);
    assembly.budget = windowed(20_000, 10_000);
    let known = usage_of(&assembly);
    assert_eq!(known.reply_reserve, 10_000);
    let source = WindowSource::Catalogue;
    let tokens = 20_000;
    assert_eq!(known.window, ContextWindow::Known { tokens, source });
    assert_eq!(known.summary_at, usage.summary_at);
}

fn round_usage(output: u64, reasoning: u64) -> Usage {
    Usage {
        input: 1_000,
        output,
        reasoning,
        cache_read: 400,
        ..Usage::default()
    }
}

/// A finished round whose request was measured, and nothing after it.
fn answered(change: impl FnOnce(&mut RoundUsage)) -> Assembly {
    let mut turn = user_turn(TURN, &"x".repeat(2_000));
    let before = Assembly::of(vec![turn.clone()]).assemble(1);
    let bytes = before.expect("assembles").request.input_bytes();
    let mut call = RoundUsage {
        usage: round_usage(150, 50),
        ..measured(bytes as u64, 0)
    };
    change(&mut call);
    turn.blocks.push(block(TURN, 1, 0, TEXT, "the answer"));
    turn.rounds.push(RoundRecord {
        round: 1,
        finish_reason: Some(FinishReason::EndTurn),
        error_class: None,
        intent_count: 0,
        admission: None,
        replay: None,
        measured: call,
    });
    Assembly::of(vec![turn])
}

#[test]
fn a_reply_is_counted_as_reported_without_its_reasoning() {
    let usage = usage_of(&answered(|_| {}));
    assert_eq!(usage.used.basis, TokenBasis::Reported);
    assert_eq!(usage.used.tokens, 1_100);
    assert_eq!(usage.cached, Some(400));
    let much = usage_of(&answered(|call| call.usage = round_usage(10_100, 10_000)));
    assert_eq!(much.used, usage.used, "reasoning that is not sent again");
}

#[test]
fn reasoning_that_is_sent_again_counts() {
    let mut assembly = answered(|_| {});
    let turn = &mut assembly.view.turns[0];
    let thinking = event_records::BlockKind::Thinking;
    turn.blocks.push(block(TURN, 1, 1, thinking, "hm"));
    assembly.caps.reasoning_replay = agent::ReasoningReplay::Required;
    let usage = usage_of(&assembly);
    assert_eq!(usage.used.basis, TokenBasis::Reported);
    assert_eq!(usage.used.tokens, 1_150);
}

#[test]
fn what_was_added_since_is_estimated_at_the_same_ratio() {
    let mut assembly = answered(|_| {});
    let turn = &mut assembly.view.turns[0];
    let bytes = turn.rounds[0].measured.context_bytes;
    let steer = session::MessageOrigin::Steer;
    let added = "y".repeat(bytes as usize);
    turn.messages.push(message(TURN, steer, 2, &added));
    let usage = usage_of(&assembly);
    assert_eq!(usage.used.basis, TokenBasis::Adjusted);
    assert_eq!(usage.used.tokens, 1_100 + 1_000);

    // A shorter prompt after an update lowers it the same way.
    let mut shorter = answered(|call| call.context_bytes += 500);
    shorter.view.turns[0].messages.truncate(1);
    let usage = usage_of(&shorter);
    assert_eq!(usage.used.basis, TokenBasis::Adjusted);
    assert!(usage.used.tokens < 1_100);
}

#[test]
fn a_reply_with_another_root_or_model_gives_only_its_ratio() {
    let other_root = Some(ContextRootId::from_bytes([1; 16]));
    let other_model = BoundedText::new("other").expect("fits");
    let cases: [Assembly; 3] = [
        answered(|call| call.root = other_root),
        answered(|call| call.profile_id = ProfileId::from_bytes([9; 16])),
        answered(|call| call.model = other_model),
    ];
    for assembly in cases {
        let usage = usage_of(&assembly);
        let turn = &assembly.view.turns[0];
        let before = turn.rounds[0].measured.context_bytes;
        let bytes = before + "the answer".len() as u64;
        assert_eq!(usage.used.basis, TokenBasis::Estimated);
        assert_eq!(usage.used.tokens, bytes * 1_000 / before);
        assert_eq!(usage.cached, None);
    }
}

#[test]
fn a_new_root_is_estimated_until_its_first_reply() {
    let id = ContextRootId::from_bytes([1; 16]);
    let text = RootText::Summary {
        text: text("so far"),
        carried_plan: None,
    };
    let root = RootView {
        id,
        anchor: session::Anchor::Turn(session::re_exports::TurnId::from_bytes([1; 16])),
        text,
        kept: Vec::new(),
    };
    let mut assembly = answered(|_| {});
    assembly.view.root = Some(root);
    assert_eq!(usage_of(&assembly).used.basis, TokenBasis::Estimated);
    assembly.view.turns[0].rounds[0].measured.root = Some(id);
    assert_eq!(usage_of(&assembly).used.basis, TokenBasis::Adjusted);
}

#[test]
fn numbers_that_cannot_be_right_are_ignored() {
    let cases: [fn(&mut RoundUsage); 3] = [
        |call| call.usage.cache_read = 1_001,
        |call| call.usage = Usage::default(),
        |call| call.context_bytes = 0,
    ];
    for change in cases {
        let assembly = answered(change);
        let bytes = assembly.assemble(2).expect("assembles");
        let bytes = bytes.request.input_bytes() as u64;
        let used = usage_of(&assembly).used;
        assert_eq!(used.basis, TokenBasis::Estimated);
        assert_eq!(used.tokens, bytes.div_ceil(ASSUMED_BYTES_PER_TOKEN));
    }
}

#[test]
fn a_reply_that_goes_back_in_another_form_is_estimated() {
    let mut assembly = answered(|_| {});
    assembly.view.turns[0].rounds[0].finish_reason = None;
    let used = usage_of(&assembly).used;
    assert_eq!(used.basis, TokenBasis::Adjusted);
    let bytes = assembly.view.turns[0].rounds[0].measured.context_bytes;
    assert_eq!(used.tokens, 1_000 + 10 * 1_000 / bytes);
}

#[test]
fn percentages_need_a_known_window() {
    let usage = worked(32_768, 4_096, 2);
    assert_eq!(
        usage.used_percent(),
        Some(18),
        "5900 of 32768, rounded down"
    );
    assert_eq!(usage.summary_percent(), Some(76));
    let mut assembly = Assembly::of(vec![rounds(100, 1, 1_000)]);
    assembly.budget = ContextBudget::assumed(10_000);
    let unknown = usage_of(&assembly);
    assert_eq!(
        (unknown.used_percent(), unknown.summary_percent()),
        (None, None)
    );
    assembly.budget = windowed(100, 100);
    assert_eq!(
        usage_of(&assembly).used_percent(),
        Some(1_100),
        "not capped"
    );
}

#[tokio::test(start_paused = true)]
async fn a_measurement_reads_what_the_next_request_sends() {
    let tools = || -> Vec<Arc<dyn agent::Tool>> {
        let deadline = Duration::from_secs(5);
        let reply = Behavior::Reply("hi");
        vec![Arc::new(FakeTool::new(
            "read_file",
            read_effects(),
            deadline,
            reply,
        ))]
    };
    let provider = FakeProvider::new(vec![text_round("done")]);
    let port = FakePort::new("");
    let long = "m".repeat(40_000);
    port.edit(|state| {
        let digest = BlobDigest::of(long.as_bytes());
        let blob = BlobRef {
            digest,
            size: long.len() as u64,
            media_type: MediaType::new("text/plain").expect("media type"),
        };
        let current = state.current.as_mut().expect("a turn");
        current.messages[0].content = Content::Blob {
            blob,
            preview: BoundedText::new("m").expect("preview"),
        };
        state.blobs = vec![(digest, long.clone().into_bytes())];
    });
    let spec = spec(Mode::Agent, TurnConfig::default());
    let setup = RequestSetup::new(
        spec.system.clone(),
        &composition(tools()),
        provider.caps,
        spec.budget,
    );
    let model = RequestModel::from(&turn_record(TURN));
    let before = measure_next(&port, &setup, &model).await.expect("measures");
    assert_eq!(before.root, None);

    run(&provider, tools(), &port, spec, CancellationToken::new()).await;
    let sent = provider.requests()[0].input_bytes() as u64;
    assert_eq!(
        before.usage.used.tokens,
        sent.div_ceil(ASSUMED_BYTES_PER_TOKEN)
    );

    port.edit(|state| state.fail_blob = true);
    let failed = measure_next(&port, &setup, &model).await;
    assert_eq!(failed.map_err(|error| error.kind()), Err(ErrorKind::Port));
}

proptest! {
    #[test]
    fn the_trigger_and_the_parts_agree_with_the_used_tokens(
        window in 1_u64..60_000,
        reply in 0_u64..8_000,
        message in 60_usize..3_000,
        count in 0_usize..12,
        each in 1_usize..2_500,
        hold in prop_oneof![
            Just(SummaryHold::None),
            Just(SummaryHold::UntilFull),
            (0_u64..70_000).prop_map(SummaryHold::Until),
        ],
        added in 0_usize..2_000,
    ) {
        let limit = window.saturating_sub(reply);
        let mut assembly = Assembly::of(vec![rounds(message, count, each)]);
        assembly.budget = windowed(window, limit);
        assembly.hold = hold;
        let usage = usage_of(&assembly);
        prop_assert_eq!(usage.summary_due(), usage.until_summary == 0);
        prop_assert_eq!(usage.summary_due(), usage.level >= UsageLevel::Due);
        prop_assert_eq!(usage.input_limit, limit.max(1));
        prop_assert!(usage.summary_at <= usage.input_limit);
        prop_assert!(usage.summary_at >= limit.saturating_sub(usage.summary_reserve));
        let parts = usage.parts;
        let sum = parts.instructions + parts.root + parts.conversation + parts.latest_results;
        prop_assert_eq!(sum, usage.used.tokens);

        let steer = session::MessageOrigin::Steer;
        let more = &"y".repeat(added);
        let turn = &mut assembly.view.turns[0];
        turn.messages.push(crate::fixtures::message(TURN, steer, 99, more));
        prop_assert!(usage_of(&assembly).used.tokens >= usage.used.tokens);
    }
}
