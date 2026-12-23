//! While nothing is trimmed, each request starts with the whole of the one before it.

use std::{collections::HashMap, sync::Arc, time::Duration};

use agent::{
    ChatRequest, FinishReason, KeptCall, ModelEvent, ProviderCaps, ReasoningReplay, ReplayFormat,
    ReplayState, Tool, re_exports::CancellationToken,
};
use hn_code_turn_engine::{ContextBudget, CutOff, Outcome, ParentEnd, TurnConfig};
use proptest::prelude::*;
use session::{
    BranchTurn, TurnState,
    re_exports::{
        BlobDigest, BlobRef, BoundedText, Content, Effects, ItemId, MediaType, Mode, ToolCallId,
        TurnId,
    },
};

use crate::fixtures::*;

const FORMAT: ReplayFormat = ReplayFormat::OpenRouterReasoningDetailsV1;

/// One model round before the last one of a turn.
#[derive(Clone, Copy, Debug)]
enum Round {
    /// Two scripts that read.
    Reads,
    /// A script that writes: refused in a read-only mode, denied in agent mode.
    Write,
    /// A call of a tool that does not exist, after a script.
    Ghost,
    /// A call whose arguments are not JSON.
    Broken,
    /// A script whose arguments are a blob, then a short one.
    Long,
    /// A script over the size limit.
    Oversized,
}

#[derive(Clone, Copy, Debug)]
enum End {
    Answer,
    /// Fails after a finished block.
    Fail,
    /// The user stops it while text streams.
    Stop,
    /// The user stops it while a tool runs.
    StopTool,
    /// The output limit drops its call.
    Cut,
}

#[derive(Clone, Copy, Debug)]
enum Steered {
    No,
    /// Waits already when the first round asks for tools.
    Early,
    /// Arrives once a tool started.
    Late,
}

#[derive(Clone, Debug)]
struct Plan {
    mode: Mode,
    rounds: Vec<Round>,
    end: End,
    steered: Steered,
    /// A message kept as a blob, over the fixed limit when `Some(true)`.
    blob: Option<bool>,
    /// Whether the model sends reasoning and its state.
    reasons: bool,
}

fn plan() -> impl Strategy<Value = Plan> {
    let mode = prop_oneof![Just(Mode::Agent), Just(Mode::Plan), Just(Mode::Ask)];
    let round = prop_oneof![
        4 => Just(Round::Reads),
        4 => Just(Round::Write),
        4 => Just(Round::Ghost),
        4 => Just(Round::Broken),
        4 => Just(Round::Long),
        1 => Just(Round::Oversized),
    ];
    let end = prop_oneof![
        3 => Just(End::Answer),
        1 => Just(End::Fail),
        1 => Just(End::Stop),
        1 => Just(End::StopTool),
        1 => Just(End::Cut),
    ];
    let steered = prop_oneof![
        3 => Just(Steered::No),
        1 => Just(Steered::Early),
        1 => Just(Steered::Late),
    ];
    let blob = prop_oneof![
        8 => Just(None),
        2 => Just(Some(false)),
        1 => Just(Some(true)),
    ];
    (
        mode,
        proptest::collection::vec(round, 0..4),
        end,
        steered,
        blob,
        any::<bool>(),
    )
        .prop_map(|(mode, rounds, end, steered, blob, reasons)| Plan {
            mode,
            rounds,
            end,
            steered,
            blob,
            reasons,
        })
}

fn caps() -> impl Strategy<Value = ProviderCaps> {
    prop_oneof![
        Just((ReasoningReplay::NotRequired, None)),
        Just((ReasoningReplay::NotRequired, Some(FORMAT))),
        Just((ReasoningReplay::Required, Some(FORMAT))),
        Just((ReasoningReplay::Required, None)),
    ]
    .prop_map(|(reasoning_replay, replay_format)| ProviderCaps {
        tool_calls: true,
        thinking: true,
        reasoning_replay,
        replay_format,
    })
}

fn steps(round: Round, reasons: bool, caps: ProviderCaps) -> Vec<Step> {
    let calls = match round {
        Round::Reads => [
            script_steps("c1", &[("read", "{}")]),
            script_steps("c2", &[("read", "{}")]),
        ]
        .concat(),
        Round::Write => script_steps("c1", &[("write", "{}")]),
        Round::Ghost => [
            script_steps("c1", &[("read", "{}")]),
            tool_steps("c2", "ghost", "{}"),
        ]
        .concat(),
        Round::Broken => tool_steps("c1", "run_script", "{\"code\":"),
        Round::Long => [
            long_script("c1", 40_000),
            script_steps("c2", &[("read", "{}")]),
        ]
        .concat(),
        Round::Oversized => long_script("c1", agent::MAX_SCRIPT_SOURCE_BYTES + 1),
    };
    let mut steps = Vec::new();
    if reasons {
        steps.push(Step::Event(ModelEvent::BlockStart {
            index: agent::BlockIndex::new(9),
            kind: agent::BlockKind::Thinking,
        }));
        steps.push(Step::Event(ModelEvent::ThinkingDelta {
            index: agent::BlockIndex::new(9),
            text: "hm".to_owned(),
        }));
        if caps.replay_format.is_some() {
            let state = ReplayState::try_new(FORMAT, "[{}]").expect("valid state");
            steps.push(Step::Event(ModelEvent::ReplayState(state)));
        }
    }
    steps.extend([start(0), delta(0, "Next step.")]);
    steps.extend(calls);
    steps.extend([usage(10), finish(FinishReason::ToolUse)]);
    steps
}

fn last_steps(end: End) -> Vec<Step> {
    match end {
        End::Answer => text_round("done"),
        End::Fail => vec![
            start(0),
            delta(0, "finished block"),
            start(1),
            delta(1, "open block"),
            Step::Fail(agent::ErrorKind::Billing),
        ],
        End::Stop => vec![start(0), delta(0, "partial"), Step::Hang],
        End::StopTool => {
            let mut steps = script_steps("c1", &[("hang", "{}")]);
            steps.push(finish(FinishReason::ToolUse));
            steps
        }
        End::Cut => {
            let mut steps = vec![start(0), delta(0, "so far")];
            steps.extend(tool_steps("c1", "run_script", "{\"code"));
            steps.push(finish(FinishReason::MaxTokens));
            steps
        }
    }
}

fn tools() -> Vec<Arc<dyn Tool>> {
    let second = Duration::from_secs(1);
    let minute = Duration::from_secs(600);
    vec![
        Arc::new(FakeTool::new(
            "read",
            read_effects(),
            second,
            Behavior::Reply("contents"),
        )),
        Arc::new(FakeTool::new(
            "write",
            write_effects(),
            second,
            Behavior::Reply("written"),
        )),
        Arc::new(FakeTool::new(
            "hang",
            read_effects(),
            minute,
            Behavior::HonourCancel,
        )),
    ]
}

/// The rows that outlive a turn.
#[derive(Default)]
struct Session {
    turns: Vec<BranchTurn>,
    blobs: Vec<(BlobDigest, Vec<u8>)>,
    parent_ends: HashMap<TurnId, ParentEnd>,
    requests: Vec<ChatRequest>,
}

impl Session {
    async fn play(&mut self, number: usize, plan: &Plan, caps: ProviderCaps) {
        let turn_id = TurnId::from_bytes([number as u8 + 1; 16]);
        let parent = self.turns.last();
        let mut turn = user_turn(turn_id, &format!("message {number}"));
        turn.turn.mode = plan.mode;
        turn.turn.parent_turn_id = parent.map(|parent| parent.turn.turn_id);
        if let Some(long) = plan.blob {
            let size = if long { 1024 * 1024 + 9 } else { 30_000 };
            let body = format!("{number}{}", "é".repeat(size / 2));
            let digest = BlobDigest::of(body.as_bytes());
            turn.messages[0].content = Content::Blob {
                blob: BlobRef {
                    digest,
                    size: body.len() as u64,
                    media_type: MediaType::new("text/plain").expect("media type"),
                },
                preview: BoundedText::new("preview").expect("fits"),
            };
            self.blobs.push((digest, body.into_bytes()));
        }
        if let Some(parent) = parent.filter(|parent| parent.turn.state == TurnState::Stopped) {
            self.parent_ends.insert(turn_id, stopped(parent));
        }
        let port = FakePort::with_mode("", plan.mode);
        port.edit(|state| {
            state.current = Some(turn);
            state.older.clone_from(&self.turns);
            state.blobs.clone_from(&self.blobs);
            state.parent_ends.clone_from(&self.parent_ends);
            let steer = Steer {
                item: ItemId::from_bytes([200; 16]),
                from_round: 2,
                text: "by the way",
            };
            match plan.steered {
                Steered::No => {}
                Steered::Early => state.steer.push(steer),
                Steered::Late => state.steer_after_native_start = Some(steer),
            }
        });
        let rounds = plan.rounds.iter();
        let mut scripts: Vec<_> = rounds.map(|r| steps(*r, plan.reasons, caps)).collect();
        scripts.push(last_steps(plan.end));
        if matches!(plan.end, End::StopTool) {
            // A steer may keep its tool from starting, and then the turn goes on.
            scripts.push(last_steps(End::Stop));
        }
        let mut provider = FakeProvider::new(scripts);
        provider.caps = caps;
        let mut spec = spec(plan.mode, TurnConfig::default());
        spec.turn_id = turn_id;
        // Nothing may be trimmed.
        spec.budget = ContextBudget::new(agent::MAX_CHAT_REQUEST_BYTES as u64);
        let cancel = CancellationToken::new();
        let stop = async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            cancel.cancel();
        };
        let running = run(&provider, tools(), &port, spec, cancel.clone());
        let (report, ()) = tokio::join!(running, stop);
        let mut ended = port
            .state
            .lock()
            .expect("lock")
            .current
            .take()
            .expect("the turn");
        ended.turn.ending_effects = Some(Effects::Possible);
        ended.turn.state = match report.outcome {
            Outcome::Completed { .. } => TurnState::Completed,
            Outcome::Stopped { .. } => TurnState::Stopped,
            Outcome::CutOff { .. } => TurnState::CutOff,
            Outcome::Failed { failure, .. } => {
                ended.turn.failure_class = Some(failure.class);
                TurnState::Failed
            }
        };
        self.blobs = port.state.lock().expect("lock").blobs.clone();
        self.turns.push(ended);
        self.requests.extend(provider.requests());
    }
}

/// What the store says about a stopped turn, beyond the branch view.
fn stopped(turn: &BranchTurn) -> ParentEnd {
    let call_id = ToolCallId::from_bytes(turn.turn.turn_id.into_bytes());
    ParentEnd {
        cut_off: CutOff {
            finished: vec![KeptCall {
                call_id,
                tool: "run_command".to_owned(),
                subject: "make".to_owned(),
                size: 10,
                exit_code: Some(0),
            }],
            ..CutOff::default()
        },
        ..ParentEnd::of(turn)
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(192))]

    #[test]
    fn each_request_starts_with_the_one_before(
        plans in proptest::collection::vec(plan(), 1..6),
        caps in caps(),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .expect("runtime");
        let mut session = Session::default();
        for (number, plan) in plans.iter().enumerate() {
            runtime.block_on(session.play(number, plan, caps));
        }
        prop_assert!(session.requests.len() >= plans.len());
        for pair in session.requests.windows(2) {
            prop_assert_eq!(pair[0].system(), pair[1].system());
            prop_assert_eq!(pair[0].tools(), pair[1].tools());
            let (before, after) = (pair[0].messages(), pair[1].messages());
            prop_assert!(after.len() > before.len());
            for (index, message) in before.iter().enumerate() {
                prop_assert!(*message == after[index], "message {} changed", index);
            }
        }
    }
}
