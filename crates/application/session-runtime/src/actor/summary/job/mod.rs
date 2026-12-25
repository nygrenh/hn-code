//! One summary, in its child task: wait for the model, then write.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use runtime_base::CancellationToken;
use session::{
    SummaryFailure, SummaryMethod,
    re_exports::{FailureMessage, Usage},
};
use turn_engine::{SummaryDraft, SummaryError, TurnConfig, TurnPhase};
use work_queue::FailureClass;

use crate::{
    ResolvedModel,
    live::{Live, ProgressOf},
    work_slots::WorkSlots,
};

/// What the writer runs with; moved into its task.
pub(super) struct Job {
    pub(super) draft: SummaryDraft,
    pub(super) model: ResolvedModel,
    pub(super) config: TurnConfig,
    pub(super) slots: Arc<WorkSlots>,
    pub(super) live: Arc<Live>,
    /// The run, for the phases this job reports.
    pub(super) of: ProgressOf,
}

impl Job {
    /// Waits for the model as long as the queue is and keeps it to the end of the summary.
    /// Cancellation ends the wait or the open request, and the failure is `Stopped`.
    pub(super) async fn run(self, cancel: CancellationToken) -> super::Report {
        let waits = |phase| self.live.progress(self.of, phase);
        let granted = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(unpaid(SummaryFailure::Stopped, None)),
            granted = self.slots.next_request(&waits) => granted.map_err(|_closed| {
                let busy = SummaryFailure::Model(FailureClass::ResourceBusy);
                unpaid(busy, Some("the master takes no model requests"))
            }),
        };
        let report = match granted {
            Ok(()) => {
                waits(TurnPhase::WaitingForModel);
                self.slots.request_sent();
                self.draft
                    .write(
                        &*self.model.provider,
                        &self.config,
                        self.model.first_event_max,
                        &cancel,
                    )
                    .await
            }
            Err(unpaid) => Err(unpaid),
        };
        self.slots.leave_model();
        report
    }
}

/// A run that made no request.
fn unpaid(failure: SummaryFailure, message: Option<&str>) -> SummaryError {
    SummaryError {
        failure,
        message: message.map(FailureMessage::truncated),
        method: SummaryMethod::Whole,
        requests: 0,
        usage: Usage::default(),
    }
}
