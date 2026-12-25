//! Starting a summary, for a `summarise` item or in the running turn, and ending its run with a
//! root or without one.
use crate::prelude::*;

use std::num::{NonZeroU16, NonZeroU32};

use event_records::{BoundedText, BoundedVec, Content, StopResult, Usage};
use id_base::{ItemId, SummaryChoiceId, SummaryId};
use time_base::Timestamp;
use work_queue::{
    Actor, Attribution, EndedBy, FailureMessage, FinishOutcome, ItemPayload, StateKind, TurnPayload,
};

use crate::{
    Anchor, CommitBuilder, ContextRoot, ContextRootCreated, ContextSummaryFailed,
    ContextSummaryStarted, IdSource, KeptMessage, ModelChoice, OpenSummary, PlannedCommit,
    RootHead, RootPlace, RootSeed, Session, StopApplied, StopOrigin, SummaryCause, SummaryFailure,
    SummaryMethod, SummaryRun, convert::queue_error, failure::violated,
};

/// What the actor knows when it starts the run of a `summarise` item.
#[derive(Clone, Debug)]
pub struct SummaryClaim {
    /// The head of the turn lane.
    pub item: ItemId,
    /// Who writes.
    pub writer: ModelChoice,
    /// The answer that chose them.
    pub choice: Option<SummaryChoiceId>,
    /// The version of the request for a summary.
    pub prompt_version: NonZeroU16,
    /// Estimated tokens of the next request without the summary.
    pub tokens_before: u64,
    /// When.
    pub at: Timestamp,
}

/// What the actor knows when a running turn starts a summary before its next request.
#[derive(Clone, Debug)]
pub struct TurnSummary {
    /// The run, minted by the turn.
    pub summary: SummaryId,
    /// Whether the provider refused the last request of the turn for its size.
    pub refused: bool,
    /// Who writes.
    pub writer: ModelChoice,
    /// The answer that chose them.
    pub choice: Option<SummaryChoiceId>,
    /// The version of the request for a summary.
    pub prompt_version: NonZeroU16,
    /// Estimated tokens of the next request without the summary.
    pub tokens_before: u64,
    /// When.
    pub at: Timestamp,
}

/// A summary that was written, with its text placed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WrittenSummary {
    /// The last thing it covers.
    pub anchor: Anchor,
    /// Its text.
    pub text: Content,
    /// Covered user messages that stay word for word, oldest first.
    pub kept: Vec<KeptMessage>,
    /// What the run cost.
    pub run: SummaryRun,
}

/// A run that wrote no summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FailedSummary {
    /// Why. `Interrupted` is planned by recovery alone.
    pub failure: SummaryFailure,
    /// A sanitised message.
    pub message: Option<FailureMessage>,
    /// How much the writer was last given.
    pub method: Option<SummaryMethod>,
    /// Model requests made.
    pub requests: u16,
    /// Their usage together.
    pub usage: Usage,
    /// How long the run took.
    pub latency_ms: u64,
}

impl FailedSummary {
    /// A failure of which nothing but the reason is known.
    pub fn unmeasured(failure: SummaryFailure) -> Self {
        Self {
            failure,
            message: None,
            method: None,
            requests: 0,
            usage: Usage::default(),
            latency_ms: 0,
        }
    }
}

impl Session {
    /// Plans the claim of a `summarise` item: `ContextSummaryStarted` after the active leaf
    /// and the item to Running.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidValue`] for another item kind, [`ErrorKind::Validation`] with
    /// `InvalidRootPlace` without an idle leaf, and the errors of the queue, builder and `ids`.
    pub fn claim_summary(
        &self,
        claim: SummaryClaim,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let SummaryClaim {
            item,
            writer,
            choice,
            prompt_version,
            tokens_before,
            at,
        } = claim;
        let row = self.live_item(item)?;
        let ItemPayload::Turn(TurnPayload::Summarise { focus }) = row.payload() else {
            return Err(session_err!(
                InvalidValue { field: "item_kind" },
                "this item does not summarise"
            ));
        };
        let leaf = self
            .state
            .tree()
            .active_leaf()
            .ok_or_else(|| violated(ValidationRule::InvalidRootPlace))?;
        let mut builder = self.begin(at);
        builder.settle_choice(item, Some(&writer), ids)?;
        builder.event(
            ids.event_id()?,
            row.submitted().by,
            ContextSummaryStarted {
                summary_id: ids.summary_id()?,
                item_id: item,
                place: RootPlace::AfterTurn(leaf),
                cause: SummaryCause::Command {
                    focus: focus.clone(),
                },
                choice_id: choice,
                prompt_version,
                writer,
                tokens_before,
            },
        )?;
        builder.queue(self.queue.claim(item, master(at)).map_err(queue_error)?);
        builder.finish()
    }

    /// Plans the end of a command's run: its root or its failure, `StopApplied` after a Stop,
    /// and the item's terminal state.
    ///
    /// The root names what was in effect and carries the plan the covered turns work on.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Validation`] with `SummaryNotRunning` when `item` runs no summary, or with
    /// the rule the root breaks; [`ErrorKind::InvalidValue`] for an interrupted end, a stopped
    /// one without its Stop, or a Stopping item without one; and the errors of the queue,
    /// builder and `ids`.
    pub fn finish_summary(
        &self,
        item: ItemId,
        result: Result<WrittenSummary, FailedSummary>,
        stop: Option<StopOrigin>,
        at: Timestamp,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let open = self
            .state
            .open_summary()
            .filter(|open| open.item_id == item && open.is_command())
            .ok_or_else(|| violated(ValidationRule::SummaryNotRunning))?;
        let stopping = self.live_item(item)?.state().kind() == StateKind::Stopping;
        let stop = stop.filter(|_| stopping);
        let invalid = || {
            session_err!(
                InvalidValue { field: "stop" },
                "this end does not fit the item's state"
            )
        };
        if stopping && stop.is_none() {
            return Err(invalid());
        }
        let mut builder = self.begin(at);
        let (outcome, applied) = match result {
            Ok(written) => {
                let event = self.summary_root(&open, written, ids)?;
                builder.event(ids.event_id()?, Actor::Master, event)?;
                (FinishOutcome::Succeeded, StopResult::CompletedFirst)
            }
            Err(failed) => {
                let outcome = match failed.failure {
                    SummaryFailure::Interrupted => return Err(invalid()),
                    SummaryFailure::Stopped => {
                        let origin = stop.ok_or_else(invalid)?;
                        (
                            FinishOutcome::Stopped {
                                by: EndedBy {
                                    actor: origin.by,
                                    stop_item: Some(origin.stop_item),
                                },
                            },
                            StopResult::Stopped,
                        )
                    }
                    failure => (
                        FinishOutcome::Failed {
                            class: failure.item_class(),
                            message: failed.message.clone(),
                        },
                        StopResult::FailedFirst,
                    ),
                };
                let by = match failed.failure {
                    SummaryFailure::Stopped => stop.map_or(Actor::Master, |stop| stop.by),
                    _ => Actor::Master,
                };
                fail_run(&mut builder, &open, failed, by, ids)?;
                outcome
            }
        };
        if let Some(origin) = stop {
            builder.event(
                ids.event_id()?,
                Actor::Master,
                StopApplied {
                    stop_item_id: origin.stop_item,
                    item_id: item,
                    result: applied,
                    cleanup_incomplete: false,
                },
            )?;
        }
        builder.queue_all(
            self.queue
                .finish(item, outcome, master(at))
                .map_err(queue_error)?,
        );
        builder.finish()
    }

    /// Plans the start of a summary in the running turn, before its next round.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Validation`] with `TurnNotRunning` without a running turn, with
    /// `InvalidRootPlace` while a round of it is open, and the errors of the builder and `ids`.
    pub fn start_turn_summary(
        &self,
        summary: TurnSummary,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let running = self.state.running();
        let running = running.ok_or_else(|| violated(ValidationRule::TurnNotRunning))?;
        let mut builder = self.begin(summary.at);
        builder.event(
            ids.event_id()?,
            Actor::Master,
            ContextSummaryStarted {
                summary_id: summary.summary,
                item_id: running.item_id(),
                place: RootPlace::BeforeRound {
                    turn: running.turn_id(),
                    round: NonZeroU32::MIN.saturating_add(running.rounds()),
                },
                cause: match summary.refused {
                    true => SummaryCause::Overflow,
                    false => SummaryCause::Automatic,
                },
                choice_id: summary.choice,
                prompt_version: summary.prompt_version,
                writer: summary.writer,
                tokens_before: summary.tokens_before,
            },
        )?;
        builder.finish()
    }

    /// Plans the end of the running turn's summary: its root or its failure. The turn goes on.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Validation`] with `SummaryNotRunning` when the running turn has no open
    /// summary, or with the rule the root breaks, and the errors of the builder and `ids`.
    pub fn finish_turn_summary(
        &self,
        result: Result<WrittenSummary, FailedSummary>,
        at: Timestamp,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let open = self
            .state
            .open_summary()
            .filter(|open| !open.is_command())
            .ok_or_else(|| violated(ValidationRule::SummaryNotRunning))?;
        let mut builder = self.begin(at);
        match result {
            Ok(written) => {
                let event = self.summary_root(&open, written, ids)?;
                builder.event(ids.event_id()?, Actor::Master, event)?;
            }
            Err(failed) => fail_run(&mut builder, &open, failed, Actor::Master, ids)?,
        }
        builder.finish()
    }

    fn summary_root(
        &self,
        open: &OpenSummary,
        written: WrittenSummary,
        ids: &mut dyn IdSource,
    ) -> Result<ContextRootCreated, Error> {
        let tree = self.state.tree();
        let turn = open.place.turn();
        Ok(ContextRootCreated {
            root: ContextRoot {
                head: RootHead {
                    id: ids.context_root_id()?,
                    previous: tree.turn(turn).and_then(|turn| turn.exit.root),
                    place: open.place,
                    anchor: written.anchor,
                },
                seed: RootSeed::Summary {
                    summary: open.summary_id,
                    text: written.text,
                    carried_plan: tree.carried_plan(turn, written.anchor.turn()),
                },
                kept: BoundedVec::new(written.kept).map_err(crate::convert::record_error)?,
            },
            run: Some(written.run),
        })
    }
}

/// Writes the failure of an open run.
pub(super) fn fail_run(
    builder: &mut CommitBuilder<'_>,
    open: &OpenSummary,
    failed: FailedSummary,
    by: Actor,
    ids: &mut dyn IdSource,
) -> Result<(), Error> {
    builder.event(
        ids.event_id()?,
        by,
        ContextSummaryFailed {
            summary_id: open.summary_id,
            failure: failed.failure,
            message: failed
                .message
                .map(|message| BoundedText::truncated(message.as_str())),
            method: failed.method,
            requests: failed.requests,
            usage: failed.usage,
            latency_ms: failed.latency_ms,
        },
    )?;
    Ok(())
}

const fn master(at: Timestamp) -> Attribution {
    Attribution {
        by: Actor::Master,
        at,
    }
}
