//! One summary, in its child task: wait for the model, then write.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use runtime_base::CancellationToken;
use session::{
    SummaryFailure, SummaryMethod,
    re_exports::{FailureMessage, Usage},
};
use tokio::time::timeout;
use turn_engine::{SummaryDraft, SummaryError, TurnConfig};
use work_queue::{FailureClass, ResourceRequest};

use crate::{MasterResources, ResolvedModel};

/// What the writer runs with; moved into its task.
pub(super) struct Job {
    pub(super) draft: SummaryDraft,
    pub(super) model: ResolvedModel,
    pub(super) config: TurnConfig,
    pub(super) resources: Arc<dyn MasterResources>,
    pub(super) resource_wait: Duration,
}

impl Job {
    /// Waits at most `resource_wait` for the model; cancellation ends the wait or the open
    /// request, and the failure is `Stopped`.
    pub(super) async fn run(self, cancel: CancellationToken) -> super::Report {
        let request = ResourceRequest::model(self.model.choice.profile_id);
        let permit = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(unpaid(SummaryFailure::Stopped, None)),
            permit = timeout(self.resource_wait, self.resources.acquire(request)) => permit,
        };
        let Ok(Ok(_permit)) = permit else {
            let busy = SummaryFailure::Model(FailureClass::ResourceBusy);
            return Err(unpaid(busy, Some("the model stayed busy")));
        };
        self.draft
            .write(&*self.model.provider, &self.config, &cancel)
            .await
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
