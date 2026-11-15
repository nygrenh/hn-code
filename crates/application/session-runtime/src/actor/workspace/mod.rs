//! The workspace lane (S3-1 §2.4): Execute, Commit and Apply items, not mode-gated,
//! each holding the worktree exclusively for the whole item.
use crate::prelude::*;

use std::{convert::Infallible, num::NonZeroUsize, sync::Arc};

use runtime_base::TaskOwner;
use session::{
    StopOrigin, WorkspaceActionFinished, WorkspaceEnd,
    re_exports::{AttemptId, BoundedText, ExecutionAttempt, ItemId, WorkspaceAction},
};
use tokio::{
    sync::oneshot,
    time::{Instant, timeout},
};
use work_queue::{
    AttemptAction, AttemptState, FailureClass, ItemPayload, Lane, ResourceRequest, WorkItem,
    WorkspacePayload, lane_head,
};

use crate::{ResourcePermit, SpoolKey, workspace::WorktreeGuard};

use super::{
    SessionActor, millis, now,
    turn::{Admission, Admitted},
};

pub(super) use job::JobReport;

use job::Job;

mod job;

/// The running workspace item's child and what its finish needs.
pub(super) struct WorkspaceJob {
    pub(super) item: ItemId,
    attempt: AttemptId,
    action: WorkspaceAction,
    pub(super) owner: TaskOwner,
    report: Option<oneshot::Receiver<JobReport>>,
    started: Instant,
    pub(super) drain_deadline: Option<Instant>,
    pub(super) stop: Option<StopOrigin>,
    // Held for the whole item; dropping it releases the worktree.
    _guard: WorktreeGuard,
}

impl WorkspaceJob {
    /// Its started attempt, for an interruption.
    pub(super) const fn attempt(&self) -> ExecutionAttempt {
        ExecutionAttempt {
            id: self.attempt,
            item: self.item,
            action: AttemptAction::WorkspaceAction,
            state: AttemptState::Started,
        }
    }
}

/// Resolves with the job's report; `None` when it ended without one.
pub(super) async fn job_report(job: Option<&mut WorkspaceJob>) -> Option<JobReport> {
    match job.and_then(|job| job.report.as_mut()) {
        Some(receiver) => receiver.await.ok(),
        None => std::future::pending().await,
    }
}

impl SessionActor {
    /// The workspace lane's head, when the lane is idle.
    pub(super) fn workspace_head(&self) -> Option<WorkItem> {
        let queue = self.session.queue();
        let lane = Lane::Workspace;
        let busy = queue
            .lane_items(&lane)
            .iter()
            .any(|item| item.state().is_executing());
        if busy {
            return None;
        }
        lane_head(queue.items(), &lane).cloned()
    }

    /// The live output key of the running workspace item.
    pub(super) fn job_key(&self) -> Option<SpoolKey> {
        self.job.as_ref().map(|job| SpoolKey::from(job.item))
    }

    /// Waits off the loop for the exclusive worktree, then `session-active`.
    pub(super) fn admit_workspace(&mut self, item: &WorkItem) -> Result<(), Error> {
        let lock = Arc::clone(&self.workspace.lock);
        let resources = Arc::clone(&self.ports.resources);
        let wait = self.config.parts().resource_wait_max;
        let need_active = self.active.is_none();
        let (sender, result) = oneshot::channel();
        let mut owner =
            TaskOwner::with_parent("workspace-admission", NonZeroUsize::MIN, &self.token);
        owner
            .spawn("admission", move |_cancel| async move {
                let admitted = async {
                    let guard = timeout(wait, lock.write_owned())
                        .await
                        .map_err(|_elapsed| crate::workspace::busy())?;
                    let permit = match need_active {
                        true => Some(resources.acquire(ResourceRequest::session_active()).await?),
                        false => None,
                    };
                    Ok((WorktreeGuard::Exclusive { _guard: guard }, permit))
                }
                .await;
                let _gone = sender.send(Admitted::Workspace(admitted));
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

    /// Claims the admitted item with its attempt and starts its job.
    pub(super) async fn on_workspace_admitted(
        &mut self,
        item: ItemId,
        admitted: Result<(WorktreeGuard, Option<ResourcePermit>), Error>,
    ) -> Result<(), Error> {
        let (guard, permit) = match admitted {
            Ok(admitted) => admitted,
            Err(error) if error.kind() == ErrorKind::WorkspaceBusy => {
                return self
                    .fail_queued(
                        item,
                        FailureClass::WorkspaceBusy,
                        "the workspace stayed busy",
                    )
                    .await;
            }
            Err(error) => return Err(error),
        };
        if self.active.is_none() {
            self.active = permit;
        }
        let Some(row) = self.session.queue().item(item).cloned() else {
            return Ok(());
        };
        let ItemPayload::Workspace(payload) = row.payload().clone() else {
            return Ok(());
        };
        let attempt = AttemptId::random()
            .map_err(|source| session_runtime_err!(Entropy, "no attempt id", source))?;
        let planned = self
            .session
            .claim_workspace_action(item, attempt, summary(&payload), now()?, &mut self.ids)
            .map_err(|source| Error::session(source, "workspace claim failed"))?;
        self.commit(planned).await?;
        self.live.open_output(SpoolKey::from(item));
        self.spawn_job(item, attempt, payload, guard)
    }

    fn spawn_job(
        &mut self,
        item: ItemId,
        attempt: AttemptId,
        payload: WorkspacePayload,
        guard: WorktreeGuard,
    ) -> Result<(), Error> {
        let action = action_of(&payload);
        let job = Job {
            item,
            payload,
            ctx: self.workspace.clone(),
            executor: Arc::clone(&self.ports.executor),
            spools: Arc::clone(&self.ports.spools),
            live: Arc::clone(&self.live),
            store_deadline: self.config.parts().store_op_deadline,
        };
        let (report_tx, report_rx) = oneshot::channel();
        let mut owner = TaskOwner::with_parent("workspace-job", NonZeroUsize::MIN, &self.token);
        owner
            .spawn("job", move |cancel| async move {
                let report = job.run(cancel).await;
                let _gone = report_tx.send(report);
                Ok::<(), Infallible>(())
            })
            .map_err(|source| session_runtime_err!(Internal, "job task not started", source))?;
        self.job = Some(WorkspaceJob {
            item,
            attempt,
            action,
            owner,
            report: Some(report_rx),
            started: Instant::now(),
            drain_deadline: None,
            stop: None,
            _guard: guard,
        });
        Ok(())
    }

    /// The job returned: join it and record its end.
    pub(super) async fn on_job_report(&mut self, report: Option<JobReport>) -> Result<(), Error> {
        let Some(mut job) = self.job.take() else {
            return Ok(());
        };
        let deadline = Instant::now() + self.config.parts().stop_drain_deadline;
        let _joined = job.owner.shutdown(deadline.into_std()).await;
        let report = report.unwrap_or_else(|| JobReport {
            end: session::WorkspaceActionEnd::Failed {
                class: FailureClass::Internal,
            },
            exit_code: None,
            revision_before: None,
            revision_after: None,
            output: None,
            preview: String::new(),
            duration: job.started.elapsed(),
        });
        self.finish_job(&job, report).await
    }

    /// The drain deadline expired: abort and join the job, record it stopped.
    pub(super) async fn on_job_drain_timeout(&mut self) -> Result<(), Error> {
        let Some(mut job) = self.job.take() else {
            return Ok(());
        };
        let _report = job.owner.shutdown(Instant::now().into_std()).await;
        let report = JobReport {
            end: session::WorkspaceActionEnd::Stopped,
            exit_code: None,
            revision_before: None,
            revision_after: None,
            output: None,
            preview: String::new(),
            duration: job.started.elapsed(),
        };
        self.finish_job(&job, report).await
    }

    /// Commits `WorkspaceActionFinished` with the item's terminal state, then unlinks
    /// its spool and releases the worktree.
    pub(super) async fn finish_job(
        &mut self,
        job: &WorkspaceJob,
        report: JobReport,
    ) -> Result<(), Error> {
        // A cancel without a Stop (shutdown) is an interruption, recorded by the caller.
        let end = match (report.end, job.stop) {
            (session::WorkspaceActionEnd::Stopped, None) => session::WorkspaceActionEnd::Failed {
                class: FailureClass::Internal,
            },
            (end, _) => end,
        };
        let event = WorkspaceActionFinished {
            item_id: job.item,
            action: job.action,
            end,
            exit_code: report.exit_code,
            revision_before: report.revision_before,
            revision_after: report.revision_after,
            output: report.output,
            output_preview: BoundedText::truncated(&report.preview),
            diff: None,
            duration_ms: millis(report.duration),
        };
        let planned = self
            .session
            .finish_workspace_action(
                WorkspaceEnd {
                    event,
                    stop: job.stop,
                },
                now()?,
                &mut self.ids,
            )
            .map_err(|source| Error::session(source, "workspace finish planning failed"))?;
        self.commit(planned).await?;
        let key = SpoolKey::from(job.item);
        self.live.close_output(key);
        let keep: Vec<SpoolKey> = self
            .open_tool_calls()
            .into_iter()
            .map(super::spools::spool_key)
            .collect();
        self.discard_spools(&keep).await;
        self.release_idle();
        Ok(())
    }

    /// Fires the running job's cancellation and arms its drain deadline.
    pub(super) fn begin_job_drain(&mut self, stop: StopOrigin) {
        let drain = self.config.parts().stop_drain_deadline;
        if let Some(job) = self.job.as_mut() {
            job.stop = Some(stop);
            if job.drain_deadline.is_none() {
                job.drain_deadline = Some(Instant::now() + drain);
            }
            job.owner.cancel();
        }
    }
}

const fn action_of(payload: &WorkspacePayload) -> WorkspaceAction {
    match payload {
        WorkspacePayload::Execute(_) => WorkspaceAction::Execute,
        WorkspacePayload::Commit { .. } => WorkspaceAction::Commit,
        WorkspacePayload::Apply { .. } => WorkspaceAction::Apply,
    }
}

/// A short human summary for `WorkspaceActionStarted`.
fn summary(payload: &WorkspacePayload) -> BoundedText<2048> {
    let text = match payload {
        WorkspacePayload::Execute(command) => command.argv.as_slice().join(" "),
        WorkspacePayload::Commit { message } => format!("commit: {}", message.as_str()),
        WorkspacePayload::Apply { .. } => "apply".to_owned(),
    };
    BoundedText::truncated(&text)
}
