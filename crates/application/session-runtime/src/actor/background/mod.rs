//! The background lane (S3-1 §2.4): `GenerateTitle`, never blocking turns or writing
//! transcript turns. Auto-title follows the first completed turn of an untitled session.
use crate::prelude::*;

use std::{convert::Infallible, num::NonZeroUsize, sync::Arc};

use runtime_base::TaskOwner;
use session::{
    StopOrigin,
    re_exports::{ItemId, TurnId},
};
use tokio::{sync::oneshot, time::Instant};
use work_queue::{
    Actor, Attribution, BackgroundPayload, EndedBy, FailureClass, FailureMessage, FinishOutcome,
    ItemPayload, Lane, LaneKey, ResourceRequest, Title, WorkItem, lane_head,
};

use super::{
    SessionActor, now,
    queue::TITLE_LANE,
    turn::{Admission, Admitted},
};

pub(super) use title::TitleReport;

use title::TitleJob;

mod auto;
mod title;

/// The running background item's child.
pub(super) struct BackgroundJob {
    pub(super) item: ItemId,
    pub(super) owner: TaskOwner,
    report: Option<oneshot::Receiver<TitleReport>>,
    pub(super) stop: Option<StopOrigin>,
    /// The title when the job started; a rename meanwhile wins over the result.
    title_at_claim: Title,
}

/// Resolves with the job's report; `None` when it ended without one.
pub(super) async fn background_report(job: Option<&mut BackgroundJob>) -> Option<TitleReport> {
    match job.and_then(|job| job.report.as_mut()) {
        Some(receiver) => receiver.await.ok(),
        None => std::future::pending().await,
    }
}

pub(super) fn title_lane() -> Result<Lane, Error> {
    LaneKey::new(TITLE_LANE)
        .map(Lane::Background)
        .map_err(|source| session_runtime_err!(Internal, "invalid lane key", source))
}

impl SessionActor {
    /// The title lane's head, when the lane is idle.
    pub(super) fn background_head(&self) -> Option<WorkItem> {
        let lane = title_lane().ok()?;
        let queue = self.session.queue();
        let busy = queue
            .lane_items(&lane)
            .iter()
            .any(|item| item.state().is_executing());
        if busy {
            return None;
        }
        lane_head(queue.items(), &lane).cloned()
    }

    /// Waits off the loop for `session-active` when it is not held.
    pub(super) fn admit_background(&mut self, item: &WorkItem) -> Result<(), Error> {
        let resources = Arc::clone(&self.ports.resources);
        let need_active = self.active.is_none();
        let (sender, result) = oneshot::channel();
        let mut owner =
            TaskOwner::with_parent("background-admission", NonZeroUsize::MIN, &self.token);
        owner
            .spawn("admission", move |_cancel| async move {
                let admitted = match need_active {
                    true => resources
                        .acquire(ResourceRequest::session_active())
                        .await
                        .map(Some),
                    false => Ok(None),
                };
                let _gone = sender.send(Admitted::Background(admitted));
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

    /// Claims the admitted item and starts its job.
    pub(super) async fn on_background_admitted(
        &mut self,
        item: ItemId,
        permit: Result<Option<crate::ResourcePermit>, Error>,
    ) -> Result<(), Error> {
        let permit = permit?;
        if self.active.is_none() {
            self.active = permit;
        }
        let Some(row) = self.session.queue().item(item).cloned() else {
            return Ok(());
        };
        let ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn }) = row.payload()
        else {
            return Ok(());
        };
        let from_turn = *from_turn;
        let at = now()?;
        let claim = self
            .session
            .queue()
            .claim(item, master(at))
            .map_err(Error::queue)?;
        let mut builder = self.session.begin(at);
        builder.queue(claim);
        let planned = builder
            .finish()
            .map_err(|source| Error::session(source, "background claim planning failed"))?;
        self.commit(planned).await?;
        self.spawn_title(item, from_turn)
    }

    fn spawn_title(&mut self, item: ItemId, from_turn: TurnId) -> Result<(), Error> {
        let parts = self.config.parts();
        let job = TitleJob {
            db: Arc::clone(&self.db),
            models: Arc::clone(&self.ports.models),
            resources: Arc::clone(&self.ports.resources),
            default_profile: self.session.state().policy().default_profile(),
            from_turn,
            store_deadline: parts.store_op_deadline,
            resource_wait: parts.resource_wait_max,
            deadline: parts.title_deadline,
        };
        let (report_tx, report_rx) = oneshot::channel();
        let mut owner = TaskOwner::with_parent("background-job", NonZeroUsize::MIN, &self.token);
        owner
            .spawn("title", move |cancel| async move {
                let report = job.run(cancel).await;
                let _gone = report_tx.send(report);
                Ok::<(), Infallible>(())
            })
            .map_err(|source| session_runtime_err!(Internal, "title task not started", source))?;
        self.background = Some(BackgroundJob {
            item,
            owner,
            report: Some(report_rx),
            stop: None,
            title_at_claim: self.session.state().title().clone(),
        });
        Ok(())
    }

    /// The job returned: join it and record its end. A failure is the item's, never the
    /// session's: the session status ignores the background lane.
    pub(super) async fn on_background_report(
        &mut self,
        report: Option<TitleReport>,
    ) -> Result<(), Error> {
        let Some(mut job) = self.background.take() else {
            return Ok(());
        };
        let deadline = Instant::now() + self.config.parts().stop_drain_deadline;
        let _joined = job.owner.shutdown(deadline.into_std()).await;
        let at = now()?;
        let report = report.unwrap_or(TitleReport::Failed(
            FailureClass::Internal,
            "title task ended without a report",
        ));
        let planned = match (job.stop, report) {
            (Some(stop), _) => self.finish_background(
                job.item,
                FinishOutcome::Stopped {
                    by: EndedBy {
                        actor: stop.by,
                        stop_item: Some(stop.stop_item),
                    },
                },
                at,
            ),
            // A rename while the job ran wins over its result.
            (None, TitleReport::Title(title))
                if self.session.state().title() == &job.title_at_claim =>
            {
                self.session
                    .finish_title_job(job.item, title, at, &mut self.ids)
                    .map_err(|source| Error::session(source, "title planning failed"))
            }
            (None, TitleReport::Title(_)) => {
                self.finish_background(job.item, FinishOutcome::Succeeded, at)
            }
            (None, TitleReport::Failed(class, message)) => self.finish_background(
                job.item,
                FinishOutcome::Failed {
                    class,
                    message: Some(FailureMessage::truncated(message)),
                },
                at,
            ),
        }?;
        self.commit(planned).await?;
        self.release_idle();
        Ok(())
    }

    fn finish_background(
        &self,
        item: ItemId,
        outcome: FinishOutcome,
        at: session::re_exports::Timestamp,
    ) -> Result<session::PlannedCommit, Error> {
        let mutations = self
            .session
            .queue()
            .finish(item, outcome, master(at))
            .map_err(Error::queue)?;
        let mut builder = self.session.begin(at);
        builder.queue_all(mutations);
        builder
            .finish()
            .map_err(|source| Error::session(source, "background finish planning failed"))
    }

    /// Cancels the running background job for a Stop; its report records `Stopped`.
    pub(super) fn stop_background(&mut self, stop: StopOrigin) {
        if let Some(job) = self.background.as_mut() {
            job.stop = Some(stop);
            job.owner.cancel();
        }
    }
}

/// Generated titles are cut to this many bytes, at a character boundary.
pub(super) const MAX_TITLE_BYTES: usize = Title::MAX_BYTES;

pub(super) fn master(at: session::re_exports::Timestamp) -> Attribution {
    Attribution {
        by: Actor::Master,
        at,
    }
}
