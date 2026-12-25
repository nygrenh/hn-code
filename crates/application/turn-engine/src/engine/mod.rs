//! The round loop: steer boundary, context, provider call, tool round, repeat.
use crate::prelude::*;

use std::{fmt, future::Future, time::Duration};

use agent::{ChatRequest, ModelCallRef, ModelProvider, ToolComposition, ToolName, ToolPorts};
use runtime_base::CancellationToken;
use session::re_exports::{
    BlockId, BoundedText, FailureClass, FailureMessage, FinishReason, ItemId, Mode, ReplyCut,
    SessionId, TurnId,
};
use tokio::time::{Instant, sleep_until, timeout_at};

use crate::{
    ContextBudget, Outcome, PartialBlock, RequestSetup, TurnConfig, TurnFact, TurnFailure,
    TurnPort, TurnReport, assemble,
    context::{ContextLoader, LoadedContext},
};

pub(crate) use halt::Halt;
use space::Asked;
pub use space::{OpeningSummary, OtherWriter};

pub use tools::script_prompt;
pub(crate) use tools::{MAX_INTENT_BYTES, MAX_RESULT_BYTES};

mod halt;
mod round;
mod space;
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
    /// The model's name, for messages.
    pub model: BoundedText<128>,
    /// The context budget.
    pub budget: ContextBudget,
    /// Deadlines and bounds.
    pub config: TurnConfig,
    /// The model server's limit from a sent request to its first event.
    pub first_event_max: Duration,
    /// Whether another model read the conversation before. A first request refused for its size
    /// then ends the turn, so that the user can choose who summarises.
    pub switched: bool,
}

impl fmt::Debug for TurnSpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TurnSpec")
            .field("session_id", &self.session_id)
            .field("turn_id", &self.turn_id)
            .field("mode", &self.mode)
            .field("model", &self.model)
            .field("system_bytes", &self.system.as_ref().map(String::len))
            .field("budget", &self.budget)
            .field("config", &self.config)
            .field("first_event_max", &self.first_event_max)
            .field("switched", &self.switched)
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
    /// The summary the user chose a writer for; written before the first round.
    pub opening: Option<OpeningSummary<'a>>,
}

impl fmt::Debug for TurnPorts<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TurnPorts")
            .field("tools", &self.tools.native_descriptors().len())
            .field("opening", &self.opening)
            .finish_non_exhaustive()
    }
}

/// Runs one claimed turn to its [`Outcome`]; the actor then commits the completion.
///
/// Every failure is an outcome, so this cannot fail. Order per round: the queue of
/// the model server, the steer boundary, the context read, a summary when the space for the
/// request runs out, `RoundStarted` acked, the provider stream, then each model parent in order. Each script admits concurrent governed native children.
/// Per child: registry and callable check, policy decision,
/// `ToolCallRequested`, an approval wait if needed, `ToolCallStarted` acked before the
/// tool executes, then `ToolCallCompleted`. Results reach the next round through the
/// context read. Rounds are bounded only by the turn budget and Stop.
///
/// A summary is written before a request once it is due, by the turn's own model in the slot of
/// the round, at most once per round. No request is shortened in any other way. A request the
/// provider refuses for its size is sent again after a summary, unless the one before was
/// refused too.
///
/// # Deadlines
///
/// Enforces `first_event_max`, then `provider_idle` and `provider_call_max` per round,
/// each tool's deadline (its requested or default deadline, capped by
/// `tool_deadline_max`) plus `tool_kill_grace`, `turn_active_budget` excluding
/// approval waits, summaries and the queue of the model server. A summary has `summary_max`. An approval wait holds no tool deadline.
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
    loader: ContextLoader,
    /// Why the provider refused the last request, if it was for its size.
    refusal: Option<TurnFailure>,
    /// Whether a summary was written in this turn.
    summarised: bool,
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
            loader: ContextLoader::default(),
            refusal: None,
            summarised: false,
        }
    }

    async fn drive(&mut self) -> Result<LoopEnd, Halt> {
        let mut asked = self.write_opening().await?;
        loop {
            let round = self.rounds.saturating_add(1);
            // First, so that the request holds every message that came during the wait.
            self.queue_for_model(round).await?;
            let request = self.next_request(round, asked.take()).await?;
            let room = request.output_room();
            let ended = match self.run_round(request).await {
                Err(Halt::Fail(failure)) if self.may_resend(&failure) => {
                    self.after_refusal(round, *failure)?;
                    continue;
                }
                ended => ended?,
            };
            self.refusal = None;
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

    /// Waits for the model server; the time counts against nothing and only a Stop ends it.
    async fn queue_for_model(&mut self, round: u32) -> Result<(), Halt> {
        let joined = Instant::now();
        let waited = self.until_stop(self.ports.port.wait_for_model(round)).await;
        self.pause(joined);
        waited
    }

    /// Awaits `wait`, which only a Stop ends early.
    async fn until_stop<T>(&self, wait: impl Future<Output = Result<T, Error>>) -> Result<T, Halt> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(Halt::Stop),
            waited = wait => waited.map_err(|error| Halt::from_error(error, &self.cancel)),
        }
    }

    /// Takes the time since `start` out of the active budget.
    fn pause(&mut self, start: Instant) {
        let passed = start.elapsed();
        self.budget_deadline += passed;
        self.paused += passed;
    }

    /// Whether the turn goes on after `failure` with a shorter conversation.
    fn may_resend(&self, failure: &TurnFailure) -> bool {
        failure.class == FailureClass::ContextTooLarge
            && self.open.is_none()
            && self.refusal.is_none()
    }

    /// Ends the refused `round`, so that the next one starts with a summary.
    fn after_refusal(&mut self, round: u32, failure: TurnFailure) -> Result<(), Halt> {
        if round == 1 && self.spec.switched && !self.summarised {
            return Err(self.does_not_fit(failure));
        }
        self.refusal = Some(failure);
        self.rounds = round;
        Ok(())
    }

    /// The steer boundary, then what the request of the next round is made of.
    async fn load_context(&mut self, round: u32) -> Result<(RequestSetup, LoadedContext), Halt> {
        let delivered = self.guard(self.ports.port.deliver_steer(round)).await?;
        self.delivered.extend(delivered);
        let setup = RequestSetup::new(
            self.spec.system.clone(),
            self.ports.tools,
            self.ports.provider.capabilities(),
            self.spec.budget,
        );
        // Taken out, because the guard borrows the run while the loader is filled.
        let mut loader = std::mem::take(&mut self.loader);
        let loaded = self.guard(loader.load(self.ports.port, &setup, None)).await;
        self.loader = loader;
        Ok((setup, loaded?))
    }

    async fn next_request(
        &mut self,
        round: u32,
        asked: Option<Asked>,
    ) -> Result<ChatRequest, Halt> {
        let (setup, loaded) = self.make_room(round, asked).await?;
        let tools = setup.tools.iter();
        self.offered = tools.map(|tool| tool.name().clone()).collect();
        let input = loaded.input(&setup);
        let call = ModelCallRef::new(self.spec.turn_id, round);
        let assembled =
            assemble(call, &input).map_err(|error| Halt::from_error(error, &self.cancel))?;
        let fact = TurnFact::RoundStarted {
            round,
            context_bytes: u64::try_from(assembled.request.input_bytes()).unwrap_or(u64::MAX),
            context_turns: assembled.turns,
        };
        self.commit(fact).await?;
        let room = loaded.budget.output_room(&assembled.request);
        Ok(assembled.request.with_output_room(room))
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
