//! `/summarise` in the turn lane: read the conversation, refuse for free, or have the
//! session's model write a summary in a child task and record its root.
use crate::prelude::*;

use std::{convert::Infallible, num::NonZeroUsize, sync::Arc};

use runtime_base::TaskOwner;
use session::{
    FailedSummary, StopOrigin, SummaryClaim, SummaryFailure, SummaryRun, WrittenSummary,
    re_exports::{FailureMessage, ItemId, SummaryFocus},
};
use tokio::{
    sync::oneshot,
    time::{Instant, timeout, timeout_at},
};
use turn_engine::{SummaryDraft, SummaryError, SummaryPlan, SummaryText};
use work_queue::{FailureClass, WorkItem};

use crate::{
    ModelPurpose, ModelRequest, ResolvedModel, active_slot::ActiveGuard, live::ProgressOf,
    work_slots::WorkSlots,
};

use super::{
    SessionActor, millis, now,
    turn::{Admission, Admitted},
};

use job::Job;

mod job;

/// What reading the conversation before a summary led to.
pub(super) enum SummaryStart {
    /// The model can write it; nothing is paid for yet.
    Ready(ResolvedModel, Box<SummaryDraft>),
    /// Nothing to do, and why.
    Refused(FailureClass, String),
}

/// The running summary's child task and what its end needs.
pub(super) struct SummaryChild {
    pub(super) item: ItemId,
    pub(super) owner: TaskOwner,
    report: Option<oneshot::Receiver<Report>>,
    started: Instant,
    stop: Option<StopOrigin>,
    // Held until the end is recorded, unless the summary waits.
    _slots: Arc<WorkSlots>,
}

type Report = Result<SummaryText, SummaryError>;

/// Resolves with the writer's result; `None` when it ended without one.
pub(super) async fn summary_report(child: Option<&mut SummaryChild>) -> Option<Report> {
    match child.and_then(|child| child.report.as_mut()) {
        Some(receiver) => receiver.await.ok(),
        None => std::future::pending().await,
    }
}

impl SummaryStart {
    /// Decides on a plan by `model`, which must be able to read what it is to summarise when
    /// another model wrote the newest turn.
    fn of(model: ResolvedModel, plan: Result<SummaryPlan, Error>) -> Self {
        let rejected = |message: &str| Self::Refused(FailureClass::Rejected, message.to_owned());
        match plan {
            Ok(SummaryPlan::Ready(draft)) => {
                let (new, old) = (&model.choice.model, draft.last_model());
                if new != old && !draft.fits() {
                    return rejected(&format!(
                        "This conversation does not fit {new}. Switch back to {old} to summarise it."
                    ));
                }
                Self::Ready(model, draft)
            }
            Ok(SummaryPlan::NothingNew) => rejected(
                "There is nothing new to summarise. The newest response always stays as it is, so try again after the next one.",
            ),
            Ok(SummaryPlan::TooShort) => rejected(
                "This conversation is too short: a summary would not free any space. Try again when it is longer.",
            ),
            Err(error) => {
                observe_base::tracing::warn!(%error, "conversation to summarise was not read");
                Self::Refused(
                    FailureClass::Internal,
                    "The conversation could not be read.".to_owned(),
                )
            }
        }
    }
}

impl SessionActor {
    /// Resolves the session's model and reads the conversation off the loop. The item heads
    /// the turn lane, so the branch stays as it is meanwhile.
    pub(super) fn admit_summary(
        &mut self,
        item: &WorkItem,
        focus: Option<SummaryFocus>,
    ) -> Result<(), Error> {
        let active = self.active.clone();
        let models = Arc::clone(&self.ports.models);
        let meter = self.usage.meter();
        let state = self.session.state();
        let profile = state.policy().default_profile();
        let leaf = state.tree().active_leaf();
        let deadline = self.config.parts().store_op_deadline;
        let (sender, result) = oneshot::channel();
        let mut owner = TaskOwner::with_parent("summary-admission", NonZeroUsize::MIN, &self.token);
        owner
            .spawn("admission", move |_cancel| async move {
                let admitted = async {
                    let share = active.share().await?;
                    let model = timeout(deadline, models.resolve(profile))
                        .await
                        .map_err(|_elapsed| Error::timeout())??;
                    let Some(model) = model else {
                        let message = "No model is selected.".to_owned();
                        let refused = SummaryStart::Refused(FailureClass::NoProfile, message);
                        return Ok((share, refused));
                    };
                    let plan = Box::pin(meter.plan_summary(leaf, &model, focus)).await;
                    Ok((share, SummaryStart::of(model, plan)))
                }
                .await;
                // A dropped receiver means the actor gave up; the permit is released here.
                let _gone = sender.send(Admitted::Summary(admitted));
                Ok::<(), Infallible>(())
            })
            .map_err(|source| {
                session_runtime_err!(Internal, "admission task not started", source)
            })?;
        self.admission = Some(Admission {
            item: item.id(),
            _owner: owner,
            result,
        });
        Ok(())
    }

    /// Records the start of the run and starts the writer, or ends the item unpaid.
    pub(super) async fn on_summary_admitted(
        &mut self,
        item: ItemId,
        admitted: Result<(ActiveGuard, SummaryStart), Error>,
    ) -> Result<(), Error> {
        let (share, start) = admitted?;
        if self.session.queue().item(item).is_none() {
            return Ok(());
        }
        let (model, draft) = match start {
            SummaryStart::Ready(model, draft) => (model, draft),
            SummaryStart::Refused(class, message) => {
                return self.fail_queued(item, class, &message).await;
            }
        };
        let claim = SummaryClaim {
            item,
            writer: model.choice.clone(),
            prompt_version: SummaryDraft::PROMPT_VERSION,
            tokens_before: draft.tokens_before(),
            at: now()?,
        };
        let planned = self
            .session
            .claim_summary(claim, &mut self.ids)
            .map_err(|source| Error::session(source, "summary claim planning failed"))?;
        self.commit(planned).await?;
        self.spawn_summary(item, model, *draft, share)
    }

    fn spawn_summary(
        &mut self,
        item: ItemId,
        model: ResolvedModel,
        draft: SummaryDraft,
        share: ActiveGuard,
    ) -> Result<(), Error> {
        let parts = self.config.parts();
        let place = self.ports.resources.model_place(ModelRequest::of_session(
            model.server.clone(),
            self.key.session_id,
            ModelPurpose::Summary,
        ));
        let slots = Arc::new(WorkSlots::new(self.active.clone(), share, place));
        let run = self.session.state().open_summary();
        let run = run.ok_or_else(|| session_runtime_err!(Internal, "no summary was started"))?;
        let job = Job {
            draft,
            model,
            config: parts.turn,
            slots: Arc::clone(&slots),
            live: Arc::clone(&self.live),
            of: ProgressOf::Summary(run.summary_id),
        };
        let (report_tx, report_rx) = oneshot::channel();
        let mut owner = TaskOwner::with_parent("session-summary", NonZeroUsize::MIN, &self.token);
        owner
            .spawn("summary", move |cancel| async move {
                let report = Box::pin(job.run(cancel)).await;
                let _gone = report_tx.send(report);
                Ok::<(), Infallible>(())
            })
            .map_err(|source| session_runtime_err!(Internal, "summary task not started", source))?;
        self.summary = Some(SummaryChild {
            item,
            owner,
            report: Some(report_rx),
            started: Instant::now(),
            stop: None,
            _slots: slots,
        });
        Ok(())
    }

    /// The writer returned: join it and record the root or the failure.
    pub(super) async fn on_summary_report(&mut self, report: Option<Report>) -> Result<(), Error> {
        let Some(mut child) = self.summary.take() else {
            return Ok(());
        };
        let deadline = Instant::now() + self.config.parts().stop_drain_deadline;
        let joined = child.owner.shutdown(deadline.into_std()).await;
        self.finish_summary(&child, report.filter(|_| joined.is_clean()))
            .await?;
        Ok(())
    }

    async fn finish_summary(
        &mut self,
        child: &SummaryChild,
        report: Option<Report>,
    ) -> Result<(), Error> {
        let latency_ms = millis(child.started.elapsed());
        let result = match report {
            Some(Ok(written)) => self.place_summary(written, latency_ms).await,
            Some(Err(error)) => Err(FailedSummary {
                failure: error.failure,
                message: error.message,
                method: Some(error.method),
                requests: error.requests,
                usage: error.usage,
                latency_ms,
            }),
            None => Err(FailedSummary {
                message: Some(FailureMessage::truncated(
                    "the summary task ended without a result",
                )),
                latency_ms,
                ..FailedSummary::unmeasured(SummaryFailure::Model(FailureClass::Internal))
            }),
        };
        let planned = self
            .session
            .finish_summary(child.item, result, child.stop, now()?, &mut self.ids)
            .map_err(|source| Error::session(source, "summary end planning failed"))?;
        self.commit(planned).await?;
        self.live.end_progress();
        Ok(())
    }

    /// Stores a long text as a blob before the root names it.
    async fn place_summary(
        &self,
        written: SummaryText,
        latency_ms: u64,
    ) -> Result<WrittenSummary, FailedSummary> {
        let run = SummaryRun {
            method: written.method,
            requests: written.requests,
            usage: written.usage,
            served_model: written.served_model,
            served_provider: written.served_provider,
            latency_ms,
        };
        match self.place_block(written.text).await {
            Ok(text) => Ok(WrittenSummary {
                anchor: written.anchor,
                text,
                kept: written.kept,
                run,
            }),
            Err(error) => {
                observe_base::tracing::warn!(%error, "summary was not stored");
                Err(FailedSummary {
                    failure: SummaryFailure::Model(FailureClass::Internal),
                    message: Some(FailureMessage::truncated("the summary could not be stored")),
                    method: Some(run.method),
                    requests: run.requests,
                    usage: run.usage,
                    latency_ms,
                })
            }
        }
    }

    /// Cancels the running summary for a Stop; its report records `Stopped`.
    pub(super) fn stop_summary(&mut self, stop: StopOrigin) {
        if let Some(child) = self.summary.as_mut() {
            child.stop = Some(stop);
            child.owner.cancel();
        }
    }

    /// Waits for the cancelled writer until `deadline` and records a real end. One the
    /// shutdown cut short is left to the interruption.
    pub(super) async fn close_summary(&mut self, deadline: Instant) -> Result<(), Error> {
        let Some(mut child) = self.summary.take() else {
            return Ok(());
        };
        let report = timeout_at(deadline, summary_report(Some(&mut child))).await;
        let _joined = child.owner.shutdown(Instant::now().into_std()).await;
        let cut_short = |report: &Report| matches!(report, Err(error) if error.failure == SummaryFailure::Stopped);
        match report.ok().flatten() {
            Some(report) if child.stop.is_some() || !cut_short(&report) => {
                self.finish_summary(&child, Some(report)).await
            }
            _ => Ok(()),
        }
    }
}
