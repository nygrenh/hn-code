//! The round loop: steer boundary, context, provider call, tool round, repeat.
use crate::prelude::*;

use std::{collections::BTreeMap, fmt, future::Future, time::Duration};

use agent::{
    ChatRequest, ModelCallRef, ModelProvider, ReasoningReplay, ToolComposition, ToolDescriptor,
    ToolName, ToolPorts,
};
use runtime_base::CancellationToken;
use session::{
    ContextLimits, ContextView, ThinkingRead, TurnState,
    re_exports::{
        BlobDigest, BlockId, FailureClass, FailureMessage, FinishReason, ItemId, Mode, ReplyCut,
        SessionId, TurnId,
    },
};
use tokio::time::{Instant, sleep_until, timeout_at};

use crate::{
    ContextBudget, ContextInput, Outcome, ParentEnd, PartialBlock, RequestModel, TrimmedView,
    TurnConfig, TurnFact, TurnFailure, TurnPort, TurnReport, assemble,
    context::{latest_sample, no_current_turn},
};

use halt::Halt;

pub use tools::script_prompt;
pub(crate) use tools::{MAX_INTENT_BYTES, MAX_RESULT_BYTES};

mod halt;
mod round;
mod texts;
mod tools;

/// What one turn runs with. A passive record the actor fills at claim.
#[derive(Clone)]
pub struct TurnSpec {
    /// The session.
    pub session_id: SessionId,
    /// The turn, already started durably.
    pub turn_id: TurnId,
    /// The turn's resolved mode.
    pub mode: Mode,
    /// The system prompt, the same in every mode.
    pub system: Option<String>,
    /// The context budget.
    pub budget: ContextBudget,
    /// Deadlines and bounds.
    pub config: TurnConfig,
}

impl fmt::Debug for TurnSpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TurnSpec")
            .field("session_id", &self.session_id)
            .field("turn_id", &self.turn_id)
            .field("mode", &self.mode)
            .field("system_bytes", &self.system.as_ref().map(String::len))
            .field("budget", &self.budget)
            .field("config", &self.config)
            .finish()
    }
}

/// The ports one turn runs against.
#[derive(Clone)]
pub struct TurnPorts<'a> {
    /// The model.
    pub provider: &'a dyn ModelProvider,
    /// The only way a model call reaches an effect; authoritative for names and effects.
    pub tools: &'a ToolComposition,
    /// The session-wide ports every tool call gets.
    pub tool_ports: ToolPorts<'a>,
    /// The session actor.
    pub port: &'a dyn TurnPort,
}

impl fmt::Debug for TurnPorts<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TurnPorts")
            .field("tools", &self.tools.native_descriptors().len())
            .finish_non_exhaustive()
    }
}

/// Runs one claimed turn to its [`Outcome`]; the actor then commits the completion.
///
/// Every failure is an outcome, so this cannot fail. Order per round: the steer
/// boundary, the context read, `RoundStarted` acked, the provider stream, then each
/// model parent in order. Each script admits concurrent governed native children.
/// Per child: registry and callable check, policy decision,
/// `ToolCallRequested`, an approval wait if needed, `ToolCallStarted` acked before the
/// tool executes, then `ToolCallCompleted`. Results reach the next round through the
/// context read. Rounds are bounded only by the turn budget and Stop.
///
/// # Deadlines
///
/// Enforces `provider_first_event`, `provider_idle` and `provider_call_max` per round,
/// each tool's deadline (its requested or default deadline, capped by
/// `tool_deadline_max`) plus `tool_kill_grace`, `turn_active_budget` excluding
/// approval waits. An approval wait holds no tool deadline.
/// Store, approval and resource waits are the port's.
///
/// # Cancellation
///
/// Firing `cancel` drops the provider stream and stops admission. A running child sees
/// the token and gets until
/// `stop_drain_deadline`; then its future is dropped and the outcome says so. The
/// function returns within `stop_drain_deadline` of the Stop, with open block text in
/// the outcome. Dropping this future is the actor's hard abort: every commit is
/// atomic and the actor closes what is open from its own state.
///
/// # Panics
///
/// Never on provider or tool input; a panicking tool or port panics the caller's task.
pub async fn run_turn(
    spec: TurnSpec,
    ports: TurnPorts<'_>,
    cancel: CancellationToken,
) -> TurnReport {
    let mut run = Run::new(spec, ports, cancel);
    let ended = run.drive().await;
    run.report(ended).await
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<TurnPorts<'static>>();
    assert_send_sync::<TurnSpec>();
};

/// The block being streamed.
struct OpenBlock {
    block: BlockId,
    index: agent::BlockIndex,
    kind: agent::BlockKind,
    text: String,
}

/// How the round loop ended without a halt.
enum LoopEnd {
    Finished(FinishReason),
    Cut(ReplyCut),
}

struct Run<'a> {
    spec: TurnSpec,
    ports: TurnPorts<'a>,
    cancel: CancellationToken,
    started: Instant,
    budget_deadline: Instant,
    drain_deadline: Option<Instant>,
    paused: Duration,
    rounds: u32,
    next_ordinal: u32,
    open: Option<OpenBlock>,
    delivered: Vec<ItemId>,
    drain_timed_out: bool,
    offered: Vec<ToolName>,
    /// How the parent of each turn ended, read once; `None` leaves it to the context view.
    parents: BTreeMap<TurnId, Option<ParentEnd>>,
    /// Blob user message texts read this turn.
    blob_cache: BTreeMap<BlobDigest, texts::Cached>,
}

impl<'a> Run<'a> {
    fn new(spec: TurnSpec, ports: TurnPorts<'a>, cancel: CancellationToken) -> Self {
        let started = Instant::now();
        let budget_deadline = started + spec.config.parts().turn_active_budget;
        Self {
            spec,
            ports,
            cancel,
            started,
            budget_deadline,
            drain_deadline: None,
            paused: Duration::ZERO,
            rounds: 0,
            next_ordinal: 0,
            open: None,
            delivered: Vec::new(),
            drain_timed_out: false,
            offered: Vec::new(),
            parents: BTreeMap::new(),
            blob_cache: BTreeMap::new(),
        }
    }

    async fn drive(&mut self) -> Result<LoopEnd, Halt> {
        loop {
            let round = self.rounds.saturating_add(1);
            let delivered = self.guard(self.ports.port.deliver_steer(round)).await?;
            self.delivered.extend(delivered);
            let request = self.next_request(round).await?;
            let room = request.output_room();
            let ended = self.run_round(request).await?;
            self.rounds = round;
            match ended.finish {
                FinishReason::ToolUse => {}
                FinishReason::MaxTokens => {
                    return Ok(LoopEnd::Cut(ReplyCut::OutputLimit {
                        output_tokens: ended.usage.output,
                        reasoning_tokens: ended.usage.reasoning,
                        limit: self.spec.budget.reached(ended.usage, room),
                    }));
                }
                FinishReason::ContentFilter => return Ok(LoopEnd::Cut(ReplyCut::ContentFilter)),
                finish => return Ok(LoopEnd::Finished(finish)),
            }
            self.run_tools(round, ended.calls).await?;
        }
    }

    async fn next_request(&mut self, round: u32) -> Result<ChatRequest, Halt> {
        let caps = self.ports.provider.capabilities();
        let limits = ContextLimits {
            max_bytes: self.spec.budget.max_bytes(),
            thinking: match caps.reasoning_replay {
                ReasoningReplay::Required => ThinkingRead::Keep,
                ReasoningReplay::NotRequired => ThinkingRead::Skip,
            },
        };
        let read = self.guard(self.ports.port.read_context(limits)).await?;
        let mut view = TrimmedView::from(read);
        let (model, hold) = match view.view.turns.last() {
            Some(turn) => (RequestModel::from(&turn.turn), turn.turn.exit.into()),
            None => return Err(Halt::from_error(no_current_turn(), &self.cancel)),
        };
        let budget = latest_sample(&view.view, &model).map_or(self.spec.budget, |sample| {
            self.spec.budget.with_sample(sample)
        });
        let blob_texts = self
            .blob_texts(&mut view, budget.effective_bytes(), caps.replay_format)
            .await?;
        let parents = self.parent_ends(&view.view).await?;
        let tools = self.offered_tools(caps);
        self.offered = tools.iter().map(|tool| tool.name().clone()).collect();
        let input = ContextInput {
            view: &view,
            system: self.spec.system.as_deref(),
            tools: &tools,
            caps,
            budget,
            blob_texts: &blob_texts,
            parents: &parents,
            model: &model,
            hold,
        };
        let call = ModelCallRef::new(self.spec.turn_id, round);
        let assembled =
            assemble(call, &input).map_err(|error| Halt::from_error(error, &self.cancel))?;
        let fact = TurnFact::RoundStarted {
            round,
            context_bytes: u64::try_from(assembled.request.input_bytes()).unwrap_or(u64::MAX),
            context_turns: assembled.turns,
        };
        self.commit(fact).await?;
        let room = budget.output_room(&assembled.request);
        Ok(assembled.request.with_output_room(room))
    }

    /// How the parents of the view's turns ended, where that can matter to a turn.
    async fn parent_ends(
        &mut self,
        view: &ContextView,
    ) -> Result<BTreeMap<TurnId, ParentEnd>, Halt> {
        let mut ends = BTreeMap::new();
        let mut before: Option<TurnState> = None;
        let opened = view.turns.iter().filter(|turn| turn.covered_rounds == 0);
        for turn in opened.map(|turn| &turn.turn) {
            let completed = before.replace(turn.state) == Some(TurnState::Completed);
            if completed || turn.parent_turn_id.is_none() {
                continue;
            }
            let end = match self.parents.get(&turn.turn_id) {
                Some(end) => end.clone(),
                None => {
                    let end = self.guard(self.ports.port.parent_end(turn.turn_id)).await?;
                    self.parents.insert(turn.turn_id, end.clone());
                    end
                }
            };
            ends.extend(end.map(|end| (turn.turn_id, end)));
        }
        Ok(ends)
    }

    fn offered_tools(&self, caps: agent::ProviderCaps) -> Vec<ToolDescriptor> {
        if !caps.tool_calls {
            return Vec::new();
        }
        self.ports.tools.advertised().to_vec()
    }

    /// Races a port call against the token and the budget; the token wins ties.
    async fn guard<T>(&self, call: impl Future<Output = Result<T, Error>>) -> Result<T, Halt> {
        self.race(call)
            .await?
            .map_err(|error| Halt::from_error(error, &self.cancel))
    }

    async fn race<T>(&self, call: impl Future<Output = T>) -> Result<T, Halt> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(Halt::Stop),
            () = sleep_until(self.budget_deadline) => Err(Halt::budget()),
            value = call => Ok(value),
        }
    }

    async fn commit(&self, fact: TurnFact) -> Result<(), Halt> {
        self.guard(self.ports.port.commit(fact)).await
    }

    /// Commits a closing fact on a path already ending; returns whether it acked.
    /// Its failure cannot change that end, and the actor's completion closes the rest.
    async fn commit_closing(&self, fact: TurnFact) -> bool {
        matches!(
            timeout_at(self.closing_deadline(), self.ports.port.commit(fact)).await,
            Ok(Ok(()))
        )
    }

    /// Waits for durable closing work of a turn that goes on. The port bounds each store
    /// operation, so only a Stop starts a deadline here. `None` when that expired.
    async fn close_running<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        tokio::pin!(work);
        tokio::select! {
            biased;
            done = &mut work => return Some(done),
            () = self.cancel.cancelled() => {}
        }
        let grace = self.spec.config.parts().stop_drain_deadline;
        timeout_at(Instant::now() + grace, work).await.ok()
    }

    fn closing_deadline(&self) -> Instant {
        self.drain_deadline
            .unwrap_or_else(|| Instant::now() + self.spec.config.parts().stop_drain_deadline)
    }

    fn take_partial(&mut self) -> Vec<PartialBlock> {
        self.open
            .take()
            .filter(|open| !open.text.is_empty())
            .map(|open| PartialBlock {
                block: open.block,
                text: open.text,
            })
            .into_iter()
            .collect()
    }

    async fn report(mut self, ended: Result<LoopEnd, Halt>) -> TurnReport {
        let pending = timeout_at(self.closing_deadline(), self.ports.port.pending_steer()).await;
        let (ended, undelivered_steer) = match pending {
            Ok(Ok(items)) => (ended, items),
            Ok(Err(error)) => (read_back_failed(ended, Some(error)), Vec::new()),
            Err(_elapsed) => (read_back_failed(ended, None), Vec::new()),
        };
        let partial = self.take_partial();
        let outcome = match ended {
            Ok(LoopEnd::Finished(finish)) => Outcome::Completed { finish },
            Ok(LoopEnd::Cut(cut)) => Outcome::CutOff { cut },
            Err(Halt::Stop) => Outcome::Stopped {
                partial,
                drain_timed_out: self.drain_timed_out,
            },
            Err(Halt::Fail(failure)) => Outcome::Failed {
                failure: *failure,
                partial,
            },
        };
        let wall = self.started.elapsed();
        TurnReport {
            outcome,
            rounds: self.rounds,
            active: wall.saturating_sub(self.paused),
            wall,
            delivered_steer: self.delivered,
            undelivered_steer,
            drain_timed_out: self.drain_timed_out,
        }
    }
}

// An actor that cannot answer cannot commit a completion either; other ends stand.
fn read_back_failed(ended: Result<LoopEnd, Halt>, source: Option<Error>) -> Result<LoopEnd, Halt> {
    match ended {
        Ok(_) => Err(Halt::Fail(Box::new(TurnFailure {
            class: FailureClass::Internal,
            message: FailureMessage::truncated("session actor did not answer at turn end"),
            retry_after: None,
            detail: None,
            source,
        }))),
        ended => ended,
    }
}
