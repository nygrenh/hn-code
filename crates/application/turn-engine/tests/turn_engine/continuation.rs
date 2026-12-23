//! Dropped calls, continuation notes, the context cutoff and result rendering.

use std::collections::BTreeMap;

use agent::{
    CallIdPrefix, ChatMessage, FinishReason, KeptCall, ModelCallRef, ModelEvent, ProviderCaps,
    ReasoningReplay,
};
use event_records::{ChildDigest, ChildGroup, NotableChild, RoundAdmission, RoundCutoff};
use hn_code_turn_engine::{
    AssembledContext, BlobTexts, ContextBudget, ContextInput, CutOff, Error, ErrorKind, Outcome,
    ParentEnd, TurnFact, assemble,
};
use session::{
    BranchTurn, BranchView, RoundRecord, TurnState,
    re_exports::{
        ArgsContent, BlobDigest, BlobRef, BoundedText, BoundedVec, Content, Effects, FailureClass,
        MediaType, ToolCallId, ToolStatus, TurnId,
    },
};

use crate::fixtures::*;

const CAPS: ProviderCaps = ProviderCaps {
    tool_calls: true,
    thinking: true,
    reasoning_replay: ReasoningReplay::NotRequired,
    replay_format: None,
};

const OLD: TurnId = TurnId::from_bytes([1; 16]);
const PARENT: TurnId = TurnId::from_bytes([2; 16]);

fn try_assemble(
    turns: Vec<BranchTurn>,
    caps: ProviderCaps,
    texts: &BlobTexts,
    parents: &BTreeMap<TurnId, ParentEnd>,
) -> Result<AssembledContext, Error> {
    assemble(ContextInput {
        call: ModelCallRef::new(TURN, 1),
        view: &BranchView {
            turns,
            truncated: false,
        },
        system: None,
        tools: composition(Vec::new()).advertised(),
        caps,
        budget: ContextBudget::default(),
        blob_texts: texts,
        parents,
    })
}

fn users(context: &AssembledContext) -> Vec<String> {
    let texts = context.request.messages().iter();
    texts
        .filter_map(|message| match message {
            ChatMessage::User { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn ended(id: TurnId, body: &str, state: TurnState, class: Option<FailureClass>) -> BranchTurn {
    let mut turn = user_turn(id, body);
    turn.turn.state = state;
    turn.turn.failure_class = class;
    turn.turn.ending_effects = Some(Effects::Possible);
    turn
}

fn current(parent: TurnId) -> BranchTurn {
    let mut turn = user_turn(TURN, "now");
    turn.turn.parent_turn_id = Some(parent);
    turn
}

fn completed_text(port: &FakePort) -> Vec<String> {
    let facts = port.facts().into_iter();
    facts
        .filter_map(|fact| match fact {
            TurnFact::BlockCompleted { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_length_finish_says_that_its_calls_never_ran() {
    let cut = Step::Event(ModelEvent::ToolCallCut);
    let open = tool_steps("c1", "run_script", "{\"code\":\"pri")[..2].to_vec();
    let ended = tool_steps("c1", "run_script", "{\"code\":\"pri");
    for (calls, count) in [
        (vec![cut.clone()], 1),
        (open, 1),
        ([ended, vec![cut.clone()]].concat(), 2),
    ] {
        let steps = [
            vec![start(0), delta(0, "Let me look.")],
            calls,
            vec![usage(10), finish(FinishReason::MaxTokens)],
        ]
        .concat();
        let port = FakePort::new("hi");
        let report = run_default(&FakeProvider::new(vec![steps]), Vec::new(), &port).await;
        assert!(matches!(
            report.outcome,
            Outcome::CutOff {
                cut: event_records::ReplyCut::OutputLimit { .. }
            }
        ));
        let texts = completed_text(&port);
        assert_eq!(texts.len(), 2);
        assert_eq!(texts[0], "Let me look.");
        assert!(
            texts[1].contains(&format!("Tool calls dropped: {count}.")),
            "{}",
            texts[1]
        );
        assert!(texts[1].contains("output limit"));
        let facts = port.facts();
        let requested = |fact: &TurnFact| matches!(fact, TurnFact::ToolCallRequested { .. });
        assert!(!facts.iter().any(requested));
    }
    // A cut call can never be part of a finished tool round.
    let steps = vec![cut, finish(FinishReason::ToolUse)];
    let port = FakePort::new("hi");
    let report = run_default(&FakeProvider::new(vec![steps]), Vec::new(), &port).await;
    assert_eq!(
        crate::deadlines::class(&report),
        FailureClass::ProviderInvalidResponse
    );
}

#[test]
fn an_unfinished_parent_adds_one_note_before_the_message() {
    let mut parent = ended(
        PARENT,
        "old",
        TurnState::Failed,
        Some(FailureClass::ProviderTimeout),
    );
    parent.rounds.push(RoundRecord {
        finish_reason: None,
        round: 1,
        intent_count: 3,
        admission: Some(RoundAdmission {
            admitted: 1,
            cutoff: Some(RoundCutoff::Failure),
        }),
        replay: None,
    });
    let turns = vec![parent, current(PARENT)];
    let context =
        try_assemble(turns, CAPS, &BlobTexts::new(), &BTreeMap::new()).expect("assembles");
    let texts = users(&context);
    let note = texts.last().expect("the current message");
    assert!(
        note.contains("the previous turn failed: the model provider timed out"),
        "{note}"
    );
    assert!(note.contains("2 generated tool calls were omitted and never ran"));
    assert!(note.contains("may have changed files"));
    assert!(note.ends_with("repeating work.]\n\nnow"), "{note}");

    for state in [TurnState::Completed, TurnState::Stopped] {
        let turns = vec![ended(PARENT, "old", state, None), current(PARENT)];
        let context =
            try_assemble(turns, CAPS, &BlobTexts::new(), &BTreeMap::new()).expect("assembles");
        assert_eq!(users(&context), [opened("old"), "now".to_owned()]);
    }
}

#[test]
fn a_cut_off_script_is_told_by_its_finished_and_unfinished_calls() {
    let call = |byte, subject: &str, exit_code| KeptCall {
        call_id: ToolCallId::from_bytes([byte; 16]),
        tool: "run_command".to_owned(),
        subject: subject.to_owned(),
        size: 2_500,
        exit_code,
    };
    let parent = ParentEnd {
        state: TurnState::Stopped,
        failure_class: None,
        effects: Some(Effects::Possible),
        omitted_calls: 0,
        cut_off: CutOff {
            finished: vec![call(1, "make \"all\"\n", Some(2))],
            more: 4,
            unfinished: vec![call(2, &"x".repeat(200), None)],
        },
    };
    let turns = vec![user_turn(TURN, "now")];
    let parents = BTreeMap::from([(TURN, parent)]);
    let context = try_assemble(turns, CAPS, &BlobTexts::new(), &parents).expect("assembles");
    let long = "x".repeat(100);
    assert_eq!(
        users(&context)[0],
        format!(
            "{WORK_NOTE}\n\n[Note from the system: the previous turn was stopped by the user. It may have \
             changed files or run commands; those effects are not undone. Finished before its \
             script ended, with the result kept: run_command \"make 'all'\", 2 KB, exit 2: \
             recall(\"01010101\"); 4 more, which recent_calls() lists. Started but not finished, \
             so it may have done part of its work: run_command \"{long}...\", 2 KB: \
             recall(\"02020202\"). Check the current state before repeating work.]\n\nnow"
        )
    );
}

#[test]
fn a_turn_over_the_context_cuts_history_for_every_descendant() {
    let too_large = || {
        let class = Some(FailureClass::ContextTooLarge);
        ended(PARENT, "huge", TurnState::Failed, class)
    };
    let turns = vec![user_turn(OLD, "oldest"), too_large(), current(PARENT)];
    let context =
        try_assemble(turns, CAPS, &BlobTexts::new(), &BTreeMap::new()).expect("assembles");
    let texts = users(&context);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].contains("its context was too large"));
    assert!(context.trimmed);

    let child = TurnId::from_bytes([3; 16]);
    let mut after = user_turn(child, "after");
    after.turn.parent_turn_id = Some(PARENT);
    let turns = vec![too_large(), after, current(child)];
    let context =
        try_assemble(turns, CAPS, &BlobTexts::new(), &BTreeMap::new()).expect("assembles");
    let texts = users(&context);
    let after = &texts[0];
    assert!(
        after.starts_with(WORK_NOTE) && after.ends_with("after"),
        "{after}"
    );
    assert!(after.contains("its context was too large"));
    assert_eq!(texts[1..], ["now"]);
}

#[tokio::test(start_paused = true)]
async fn the_port_supplies_the_note_when_the_view_lost_the_parent() {
    let port = FakePort::new("now");
    port.edit(|state| {
        state.current.as_mut().expect("current").turn.parent_turn_id = Some(PARENT);
        let end = ParentEnd {
            state: TurnState::Interrupted,
            failure_class: None,
            effects: Some(Effects::None),
            omitted_calls: 0,
            cut_off: CutOff::default(),
        };
        state.parent_ends.insert(TURN, end);
    });
    let provider = FakeProvider::new(vec![text_round("ok")]);
    run_default(&provider, Vec::new(), &port).await;
    let requests = provider.requests();
    assert!(
        matches!(&requests[0].messages()[0], ChatMessage::User { text }
        if text.contains("was interrupted. It changed nothing."))
    );
}

#[test]
fn a_current_turn_over_the_request_bound_is_too_large_and_an_older_one_is_dropped() {
    let text = "x".repeat(1024 * 1024);
    let digest = BlobDigest::of(text.as_bytes());
    let mut texts = BlobTexts::new();
    texts.insert(digest, text.clone(), true);
    // Each message is within its own limit; together they pass the bound.
    let big = |mut turn: BranchTurn| {
        turn.messages[0].content = Content::Blob {
            blob: BlobRef {
                digest,
                size: text.len() as u64,
                media_type: MediaType::new("text/plain").expect("media type"),
            },
            preview: BoundedText::truncated("x"),
        };
        let count = agent::MAX_CHAT_REQUEST_BYTES / text.len() + 1;
        turn.messages = vec![turn.messages.remove(0); count];
        turn
    };
    let error = try_assemble(
        vec![big(user_turn(TURN, ""))],
        CAPS,
        &texts,
        &BTreeMap::new(),
    )
    .expect_err("over the bound");
    assert_eq!(
        error.kind(),
        ErrorKind::Agent {
            kind: agent::ErrorKind::ContextTooLarge
        }
    );
    let turns = vec![big(user_turn(OLD, "")), user_turn(TURN, "now")];
    let context = try_assemble(turns, CAPS, &texts, &BTreeMap::new()).expect("assembles");
    assert_eq!(users(&context), [opened("now")]);
}

#[tokio::test(start_paused = true)]
async fn a_malformed_call_in_history_stays_sendable_over_later_rounds() {
    let mut old = user_turn(OLD, "old");
    let mut call = tool_record(OLD, 1, 0, "bad", Some(ToolStatus::NotPermitted));
    call.decision = session::ToolDecision::NotPermitted;
    call.args = ArgsContent::Inline(BoundedText::new("{\"code\":\"unfinished").expect("fits"));
    old.tool_calls.push(call);
    let port = FakePort::new("hi");
    port.edit(|state| state.older.push(old));
    let mut broken = tool_steps("c1", "run_script", "{\"code\":");
    broken.push(finish(FinishReason::ToolUse));
    let rounds = vec![
        broken.clone(),
        tool_round("c2", "ghost"),
        text_round("done"),
    ];
    let provider = FakeProvider::new(rounds);
    let report = run_default(&provider, Vec::new(), &port).await;
    assert!(matches!(report.outcome, Outcome::Completed { .. }));
    let requests = provider.requests();
    assert_eq!(requests.len(), 3);
    for (request, calls) in requests.iter().zip([1, 2, 3]) {
        let mut seen = 0;
        for message in request.messages() {
            let ChatMessage::Assistant { tool_calls, .. } = message else {
                continue;
            };
            for call in tool_calls {
                seen += 1;
                assert_eq!(call.name().as_str(), "run_script");
                let json: serde_json::Value =
                    serde_json::from_str(call.arguments().as_str()).expect("valid JSON");
                assert!(json["code"].is_string());
            }
        }
        assert_eq!(seen, calls);
    }
}

#[test]
fn a_failed_script_shows_output_then_the_error_then_its_calls() {
    let child = ToolCallId::from_bytes([9; 16]);
    let mut call = tool_record(TURN, 1, 0, "c1", Some(ToolStatus::Error));
    call.duration_ms = Some(1_250);
    call.summary = Some(BoundedText::truncated("line 3: ValueError: boom"));
    call.output_preview = Some(BoundedText::truncated(
        "head\n[... lines 2-9 of 10 not shown ...]\ntail\n",
    ));
    call.capture = Some(event_records::ToolCapture {
        state: event_records::CaptureState::Capped,
        retained_start: 0,
        retained_bytes: 100,
        total_bytes: Some(120),
        loss: Some(event_records::CaptureLoss::Limit),
        inline: None,
    });
    call.child_digest = Some(ChildDigest {
        total: 3,
        started: 2,
        ok: 1,
        error: 1,
        cancelled: 1,
        nonzero_exit: 1,
        partial_effects: event_records::Effects::Possible,
        notable: BoundedVec::new(vec![NotableChild {
            id: child,
            ordinal: 1,
            group: ChildGroup::RunCommand,
            status: ToolStatus::Error,
            exit_code: Some(2),
            partial_effects: event_records::Effects::Possible,
        }])
        .expect("fits"),
        unreleased_effects: 1,
        unreleased_first_names: BoundedVec::new(vec![BoundedText::truncated("write")])
            .expect("fits"),
        ..ChildDigest::default()
    });
    let id = CallIdPrefix::short(call.tool_call_id);
    let mut turn = user_turn(TURN, "now");
    turn.tool_calls.push(call);
    let context =
        try_assemble(vec![turn], CAPS, &BlobTexts::new(), &BTreeMap::new()).expect("assembles");
    let result = context
        .request
        .messages()
        .iter()
        .find_map(|message| match message {
            ChatMessage::ToolResult { content, .. } => Some(content.clone()),
            _ => None,
        });
    let want = format!(
        "tool call failed; 1.2 s; 3 inner calls\n\
         [stdout before error]\n\
         head\n[... lines 2-9 of 10 not shown ...]\ntail\n\
         [stdout truncated: 100 bytes captured of 120 printed. Do not print them all again: filter them \
         in a new script, for example print([line for line in recall(\"{id}\")[\"text\"]\
         .splitlines() if \"error\" in line][:40])]\n\
         line 3: ValueError: boom\n\
         Calls made before failure (effects are not undone): 3 made, 2 started; 1 ok, 1 failed, 1 cancelled\n\
         - call 1 run_command: failed, exit code 2, partial effects are possible (id 09090909)\n\
         1 command exited nonzero\n\
         Partial effects are possible; check before retrying.\n\
         1 call never awaited and did not run: write\n\
         [recent_calls(script_id=\"{id}\") in a script lists its calls]"
    );
    assert_eq!(result.expect("result"), want);
}

#[test]
fn later_requests_say_that_a_reply_was_cut() {
    use session::re_exports::FinishReason as Finish;
    for (finish, wrote, expected) in [
        (
            Finish::MaxTokens,
            true,
            "your previous reply was cut off, because it reached its output limit",
        ),
        (
            Finish::MaxTokens,
            false,
            "your previous reply was cut off, because it reached its output limit",
        ),
        (
            Finish::ContentFilter,
            true,
            "your previous reply was cut off, because the provider's content filter",
        ),
    ] {
        let mut parent = ended(PARENT, "go", TurnState::CutOff, None);
        parent.turn.ending_effects = None;
        if wrote {
            parent.blocks.push(block(
                PARENT,
                1,
                1,
                session::re_exports::BlockKind::Text,
                "half",
            ));
        } else {
            parent.blocks.push(block(
                PARENT,
                1,
                1,
                session::re_exports::BlockKind::Thinking,
                "hm",
            ));
        }
        parent.rounds.push(RoundRecord {
            round: 1,
            finish_reason: Some(finish),
            intent_count: 0,
            admission: None,
            replay: None,
        });
        let context = try_assemble(
            vec![parent, current(PARENT)],
            CAPS,
            &BlobTexts::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        let texts = users(&context);
        // The note opens the next user message instead of adding one.
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(texts[0].ends_with("go"), "{texts:?}");
        assert!(texts[1].contains(expected), "{texts:?}");
        assert!(texts[1].ends_with("\n\nnow"), "{texts:?}");
        let assistants = context.request.messages().iter();
        let assistants = assistants.filter(|m| matches!(m, ChatMessage::Assistant { .. }));
        assert_eq!(assistants.count(), usize::from(wrote));
    }
}
