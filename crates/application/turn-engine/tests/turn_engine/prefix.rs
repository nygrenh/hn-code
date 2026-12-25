//! Each request starts with the whole of the one before it, as long as
//! both start from the same context root.

use std::{collections::HashMap, num::NonZeroU32, sync::Arc, time::Duration};

use agent::{
    ChatMessage, ChatRequest, FinishReason, KeptCall, ModelEvent, ProviderCaps, ReasoningReplay,
    ReplayFormat, ReplayState, Tool, re_exports::CancellationToken,
};
use hn_code_turn_engine::{
    ContextBudget, CutOff, Outcome, ParentEnd, RequestModel, RequestSetup, SummaryOrder,
    SummaryPlan, TurnConfig, plan_summary,
};
use proptest::prelude::*;
use session::{
    Anchor, BranchTurn, KeptText, PlanText, RootText, RootView, SummaryMethod, TurnState,
    re_exports::{
        BlobDigest, BlobRef, BoundedText, Content, ContextRootId, Effects, ItemId, MediaType, Mode,
        PlanId, ToolCallId, TurnId,
    },
};

use crate::{fixtures::*, summary::GOOD};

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
    /// The root made after the turn.
    root: Rooted,
    /// Whether a summary runs inside the turn, before its third round.
    split: bool,
    /// Whether a model is asked for a summary after the turn.
    writes: bool,
}

/// A context root made after a turn.
#[derive(Clone, Copy, Debug)]
enum Rooted {
    No,
    /// A summary up to one of the last places, counted back from the newest round.
    Summary {
        back: usize,
        keeps: bool,
        carries: bool,
    },
    /// The next turn carries out a plan, from a root of its own or not.
    Plan {
        fresh: bool,
    },
    /// The user undoes the root, or selects an earlier or a later one again.
    Select(usize),
}

/// A request for a summary made after a turn.
struct Written {
    /// How many requests the session had made.
    after: usize,
    root: Option<ContextRootId>,
    messages: Vec<ChatMessage>,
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
        rooted(),
        prop::bool::weighted(0.2),
        any::<bool>(),
    )
        .prop_map(
            |(mode, rounds, end, steered, blob, reasons, root, split, writes)| Plan {
                mode,
                rounds,
                end,
                steered,
                blob,
                reasons,
                root,
                split,
                writes,
            },
        )
}

fn rooted() -> impl Strategy<Value = Rooted> {
    prop_oneof![
        4 => Just(Rooted::No),
        2 => (0_usize..6, any::<bool>(), any::<bool>()).prop_map(|(back, keeps, carries)| {
            Rooted::Summary { back, keeps, carries }
        }),
        2 => any::<bool>().prop_map(|fresh| Rooted::Plan { fresh }),
        3 => (0_usize..4).prop_map(Rooted::Select),
    ]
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
    /// The root each request started from.
    roots: Vec<Option<ContextRootId>>,
    /// The root in effect.
    root: Option<RootView>,
    /// Every root made, for undo and redo.
    all_roots: Vec<RootView>,
    written: Vec<Written>,
    made: u8,
    /// The plan the next turn carries out.
    start: Option<PlanText>,
    /// The latest plan a turn carried out.
    carried: Option<PlanText>,
}

impl Session {
    async fn play(&mut self, number: usize, plan: &Plan, caps: ProviderCaps) {
        let turn_id = TurnId::from_bytes([number as u8 + 1; 16]);
        let parent = self.turns.last();
        let mut turn = user_turn(turn_id, &format!("message {number}"));
        let start = self.start.take();
        // Accepting a plan switches to "Do the work".
        let mode = start.as_ref().map_or(plan.mode, |_| Mode::Agent);
        turn.turn.mode = mode;
        if let Some(start) = start {
            turn.turn.plan_id = Some(start.plan_id);
            turn.plan = Some(start.clone());
            self.carried = Some(start);
            if number.is_multiple_of(2) {
                turn.messages[0].content = text("");
            }
        }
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
        let split = plan.split.then(|| {
            let anchor = Anchor::Round {
                turn: turn_id,
                round: NonZeroU32::MIN,
            };
            self.summary(anchor, plan.reasons, false)
        });
        let port = FakePort::with_mode("", mode);
        port.edit(|state| {
            state.current = Some(turn);
            state.older.clone_from(&self.turns);
            state.blobs.clone_from(&self.blobs);
            state.parent_ends.clone_from(&self.parent_ends);
            state.root.clone_from(&self.root);
            state.root_before = split.map(|root| (3, root));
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
        let mut spec = spec(mode, TurnConfig::default());
        spec.turn_id = turn_id;
        spec.budget = ContextBudget::assumed(agent::MAX_CHAT_REQUEST_BYTES as u64);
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
        {
            let mut state = port.state.lock().expect("lock");
            self.blobs.clone_from(&state.blobs);
            self.roots.append(&mut state.roots_read);
            self.root = state.root.take();
        }
        self.turns.push(ended);
        self.requests.extend(provider.requests());
        if plan.writes {
            self.write(caps).await;
        }
        match plan.root {
            Rooted::Select(back) => {
                let index = self.all_roots.len().checked_sub(back);
                self.root = index.and_then(|index| self.all_roots.get(index)).cloned();
            }
            Rooted::No => {}
            Rooted::Summary {
                back,
                keeps,
                carries,
            } => {
                let places = self.places();
                let anchor = places[places.len() - 1 - back.min(places.len() - 1)];
                self.root = Some(self.summary(anchor, keeps, carries));
                self.all_roots.extend(self.root.clone());
            }
            Rooted::Plan { fresh } => {
                let id = self.root_id();
                let plan = plan_text(self.made);
                if fresh {
                    self.root = Some(RootView {
                        id,
                        anchor: Anchor::Turn(turn_id),
                        text: RootText::Plan(plan.clone()),
                        kept: Vec::new(),
                    });
                    self.all_roots.extend(self.root.clone());
                }
                self.start = Some(plan);
            }
        }
    }

    /// Asks for a summary of everything so far and keeps the request.
    async fn write(&mut self, caps: ProviderCaps) {
        let port = FakePort::new("");
        port.edit(|state| {
            state.current = None;
            state.older.clone_from(&self.turns);
            state.blobs.clone_from(&self.blobs);
            state.parent_ends.clone_from(&self.parent_ends);
            state.root.clone_from(&self.root);
        });
        let budget = ContextBudget::assumed(agent::MAX_CHAT_REQUEST_BYTES as u64);
        let system = spec(Mode::Agent, TurnConfig::default()).system;
        let setup = RequestSetup::new(system, &composition(tools()), caps, budget);
        let model = RequestModel::from(&turn_record(TURN));
        let order = SummaryOrder::command(None);
        let plan = plan_summary(&port, setup, &model, order).await;
        let SummaryPlan::Ready(draft) = plan.expect("plans") else {
            return;
        };
        let mut provider = FakeProvider::new(vec![text_round(GOOD)]);
        provider.caps = caps;
        let cancel = CancellationToken::new();
        let config = TurnConfig::default();
        let written = draft.write(&provider, &config, FIRST_EVENT_MAX, &cancel);
        let Ok(written) = written.await else { return };
        if written.method == SummaryMethod::Whole {
            let request = provider.requests().remove(0);
            let last = self.requests.last().expect("a request");
            assert_eq!(
                (request.system(), request.tools()),
                (last.system(), last.tools())
            );
            self.written.push(Written {
                after: self.requests.len(),
                root: self.root.as_ref().map(|root| root.id),
                messages: request.messages().to_vec(),
            });
        }
    }

    /// Everywhere a summary may end, oldest first.
    fn places(&self) -> Vec<Anchor> {
        let turns = self.turns.iter().flat_map(|turn| {
            let id = turn.turn.turn_id;
            let rounds = turn.rounds.iter().map(move |round| Anchor::Round {
                turn: id,
                round: NonZeroU32::new(round.round).expect("rounds count from one"),
            });
            rounds.chain([Anchor::Turn(id)])
        });
        turns.collect()
    }

    fn root_id(&mut self) -> ContextRootId {
        self.made += 1;
        ContextRootId::from_bytes([self.made; 16])
    }

    /// A summary up to `anchor` that may keep the first message, cut, and carry the plan.
    fn summary(&mut self, anchor: Anchor, keeps: bool, carries: bool) -> RootView {
        let first = self.turns.first().and_then(|turn| turn.messages.first());
        let kept = first.filter(|_| keeps).map(|message| KeptText {
            message: message.clone(),
            kept_bytes: NonZeroU32::new(5),
        });
        RootView {
            id: self.root_id(),
            anchor,
            text: RootText::Summary {
                text: text("what happened"),
                carried_plan: self.carried.clone().filter(|_| carries),
            },
            kept: kept.into_iter().collect(),
        }
    }
}

fn plan_text(number: u8) -> PlanText {
    PlanText {
        plan_id: PlanId::from_bytes([number; 16]),
        title: "Tidy up".to_owned(),
        body: "Do it.".to_owned(),
    }
}

/// What the store says about a stopped turn, beyond the context view.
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
        prop_assert_eq!(session.requests.len(), session.roots.len());
        for (pair, roots) in session.requests.windows(2).zip(session.roots.windows(2)) {
            prop_assert_eq!(pair[0].system(), pair[1].system());
            prop_assert_eq!(pair[0].tools(), pair[1].tools());
            let (before, after) = (pair[0].messages(), pair[1].messages());
            if roots[0] != roots[1] {
                let ChatMessage::User { text } = &after[0] else {
                    panic!("a request starts with a user message");
                };
                let summary = "[Note from the system: the earlier conversation was summarised";
                let rooted =
                    text.starts_with(summary) || text.starts_with("[The plan the user accepted]");
                prop_assert_eq!(rooted, roots[1].is_some(), "the root in effect opens it");
                let own = roots[1].is_none_or(|id| {
                    !text.starts_with(summary) || text.contains(&format!("<summary {id}>"))
                });
                prop_assert!(own, "it is the selected one");
                continue;
            }
            prop_assert!(after.len() > before.len());
            for (index, message) in before.iter().enumerate() {
                prop_assert!(*message == after[index], "message {} changed", index);
            }
        }
        for written in &session.written {
            let (request, covered) = written.messages.split_last().expect("the last message");
            let asks = matches!(request, ChatMessage::User { text }
                if text.starts_with("Do not continue the task."));
            prop_assert!(asks, "one message at the end asks for the summary");
            let last = written.after - 1;
            if session.roots[last] == written.root {
                // The writer does not get a message that was never answered.
                let sent = session.requests[last].messages();
                prop_assert!(covered.starts_with(sent) || sent.starts_with(covered));
            }
            // The next request extends the same start.
            if session.roots.get(written.after) == Some(&written.root) {
                prop_assert!(session.requests[written.after].messages().starts_with(covered));
            }
        }
    }
}
