//! Projects summary runs and context roots into the view.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use event_log::EncodedRecord;
use event_records::{
    ContextRootCreated, ContextRootSelected, ContextSeed as RecordSeed, ContextSummaryFailed,
    ContextSummaryStarted, SummaryFailure,
};
use id_base::SummaryId;
use protocol::SummaryProgress;

use super::SessionModel;
use crate::view::{
    ContextAnchor, ContextPlace, ContextRootView, ContextSeed, FailureClass, IntegrityFailure,
    KeptMessageView, SessionChange, SummaryCause, SummaryProblem, SummarySpent, SummaryState,
    SummaryView, TurnPhase,
};
use crate::wire::events::{actor_view, content_view, usage_view};

impl SessionModel {
    pub(super) fn summary_started(
        &mut self,
        record: &EncodedRecord,
        body: ContextSummaryStarted,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        self.require_turn(body.at_turn_id, seq)?;
        let summaries = &mut self.view.summaries;
        if summaries.running().is_some() || summaries.run(body.summary_id).is_some() {
            return Err(Self::invalid(seq));
        }
        summaries.runs.push(Arc::new(SummaryView {
            id: body.summary_id,
            item: body.item_id,
            place: ContextPlace {
                turn: body.at_turn_id,
                before_round: body.before_round,
            },
            cause: SummaryCause::from_code(body.cause.code()),
            focus: body.focus.map(event_records::BoundedText::into_string),
            profile: body.profile_id,
            provider_kind: body.provider_kind.into_string(),
            model: body.model.into_string(),
            tokens_before: body.tokens_before,
            by: actor_view(header.actor()),
            started_at: header.occurred_at(),
            state: SummaryState::STARTED,
        }));
        changes.push(SessionChange::Summary(body.summary_id));
        Ok(())
    }

    pub(super) fn summary_failed(
        &mut self,
        record: &EncodedRecord,
        body: ContextSummaryFailed,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let state = SummaryState::Failed {
            problem: problem(body.failure),
            message: body.message.map(event_records::BoundedText::into_string),
            spent: SummarySpent {
                requests: body.requests,
                usage: usage_view(body.usage),
                latency_ms: body.latency_ms,
            },
            at: record.record().occurred_at(),
        };
        self.end_summary(record, body.summary_id, state)?;
        changes.push(SessionChange::Summary(body.summary_id));
        Ok(())
    }

    pub(super) fn context_root_created(
        &mut self,
        record: &EncodedRecord,
        body: ContextRootCreated,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        let known = |root| self.view.summaries.root(root).is_some();
        if known(body.root_id) || body.previous_root_id.is_some_and(|root| !known(root)) {
            return Err(Self::invalid(seq));
        }
        self.require_turn(body.anchor_turn_id, seq)?;
        self.turn_mut(body.at_turn_id, seq)?.context_root = Some(body.root_id);
        let seed = match body.seed {
            RecordSeed::Plan => ContextSeed::Plan,
            RecordSeed::Summary(summary) => {
                let written = SummaryState::Written {
                    root: body.root_id,
                    spent: SummarySpent {
                        requests: summary.requests,
                        usage: usage_view(summary.usage),
                        latency_ms: summary.latency_ms,
                    },
                    at: header.occurred_at(),
                };
                self.end_summary(record, summary.summary_id, written)?;
                changes.push(SessionChange::Summary(summary.summary_id));
                ContextSeed::Summary {
                    run: summary.summary_id,
                    text: content_view(summary.content),
                }
            }
        };
        let kept = body.kept_messages.into_vec().into_iter();
        self.view.summaries.roots.push(Arc::new(ContextRootView {
            id: body.root_id,
            previous: body.previous_root_id,
            place: ContextPlace {
                turn: body.at_turn_id,
                before_round: body.before_round,
            },
            anchor: ContextAnchor {
                turn: body.anchor_turn_id,
                round: body.anchor_round,
            },
            seed,
            plan: body.plan_id,
            kept: kept
                .map(|kept| KeptMessageView {
                    message: kept.message_id,
                    kept_bytes: kept.kept_bytes,
                })
                .collect(),
            at: header.occurred_at(),
        }));
        changes.push(SessionChange::ContextRoot(body.at_turn_id));
        Ok(())
    }

    pub(super) fn context_root_selected(
        &mut self,
        seq: u64,
        body: &ContextRootSelected,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let known = |root| self.view.summaries.root(root).is_some();
        if body.root_id.is_some_and(|root| !known(root)) {
            return Err(Self::invalid(seq));
        }
        self.turn_mut(body.turn_id, seq)?.context_root = body.root_id;
        changes.push(SessionChange::ContextRoot(body.turn_id));
        Ok(())
    }

    /// Latest phase of the running summary; one of another run is ignored.
    pub(crate) fn apply_summary_progress(
        &mut self,
        progress: &SummaryProgress,
    ) -> Option<SessionChange> {
        let run = self.view.summaries.runs.last_mut()?;
        if run.id != progress.summary_id || !run.state.is_running() {
            return None;
        }
        Arc::make_mut(run).state = SummaryState::Running {
            phase: Some(TurnPhase::from_code(progress.phase.get())),
            ahead: progress.ahead,
        };
        Some(SessionChange::Summary(progress.summary_id))
    }

    /// Ends the open run, which must be `id`.
    fn end_summary(
        &mut self,
        record: &EncodedRecord,
        id: SummaryId,
        state: SummaryState,
    ) -> Result<(), IntegrityFailure> {
        let open = self.view.summaries.runs.last_mut();
        let run = open
            .filter(|run| run.id == id && run.state.is_running())
            .ok_or_else(|| Self::invalid(record.record().seq().get()))?;
        Arc::make_mut(run).state = state;
        Ok(())
    }
}

const fn problem(failure: SummaryFailure) -> SummaryProblem {
    match failure {
        SummaryFailure::Model(class) => {
            SummaryProblem::Model(FailureClass::from_code(class.code()))
        }
        SummaryFailure::UnusableAnswer => SummaryProblem::UnusableAnswer,
        SummaryFailure::NotSmaller => SummaryProblem::NotSmaller,
        SummaryFailure::TooLong => SummaryProblem::TooLong,
        SummaryFailure::Stopped => SummaryProblem::Stopped,
        SummaryFailure::Interrupted => SummaryProblem::Interrupted,
    }
}
