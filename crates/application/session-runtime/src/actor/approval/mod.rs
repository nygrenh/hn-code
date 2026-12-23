//! Durable approvals (S3-1 §2.9): waits, answers, the per-session timeout.
use crate::prelude::*;

use event_records::{self as records, ApprovalOutcome};
use session::{
    ApprovalDecision, ApprovalRecord, ApprovalResolution, ApprovalState, ConflictCurrent,
    IdempotencyOutcome, IdempotencyRecord, approval_digest,
    re_exports::{ApprovalId, ArgsContent, Attribution, BlobDigest},
};
use tokio::time::{Instant, timeout};
use turn_engine::{ApprovalCancel, ApprovalVerdict};

use crate::{ApprovalResponded, RespondApprovalRequest, RuntimeEntity, port::EngineReply};

use super::{SessionActor, now, work::Seen};

/// One pending approval of the running turn.
pub(super) struct Waiter {
    reply: Option<EngineReply<ApprovalVerdict>>,
    deadline: Option<Instant>,
}

impl SessionActor {
    /// Starts the wait of a committed `ApprovalRequested`, with its optional timeout.
    pub(super) fn approval_requested(&mut self, approval: ApprovalId, deadline: Option<Instant>) {
        self.approvals.insert(
            approval,
            Waiter {
                reply: None,
                deadline,
            },
        );
    }

    /// The engine waits: answer at once when resolved, else when it resolves.
    pub(super) async fn await_approval(
        &mut self,
        approval: ApprovalId,
        reply: EngineReply<ApprovalVerdict>,
    ) {
        let state = self
            .session
            .state()
            .approval(approval)
            .map(|entry| entry.state);
        match state {
            Some(ApprovalState::Pending) => match self.approvals.get_mut(&approval) {
                Some(waiter) => waiter.reply = Some(reply),
                None => self.approval_requested_with(approval, reply),
            },
            Some(ApprovalState::Resolved(resolution)) => {
                let reason = if resolution == ApprovalResolution::Denied {
                    match self.approval_row(approval).await {
                        Ok(row) => row
                            .and_then(|row| row.deny_reason)
                            .map(|reason| reason.as_str().to_owned()),
                        Err(source) => {
                            let _gone = reply.send(Err(turn_engine::Error::port(
                                "approval read failed",
                                source,
                            )));
                            return;
                        }
                    }
                } else {
                    None
                };
                let _gone = reply.send(Ok(verdict(resolution.outcome(), reason)));
            }
            None => {
                let error = session_runtime_err!(
                    NotFound {
                        entity: RuntimeEntity::Approval
                    },
                    "no such approval"
                );
                let _gone = reply.send(Err(turn_engine::Error::port("unknown approval", error)));
            }
        }
    }

    fn approval_requested_with(
        &mut self,
        approval: ApprovalId,
        reply: EngineReply<ApprovalVerdict>,
    ) {
        self.approvals.insert(
            approval,
            Waiter {
                reply: Some(reply),
                deadline: None,
            },
        );
    }

    /// The earliest approval timeout.
    pub(super) fn approval_deadline(&self) -> Option<Instant> {
        self.approvals
            .values()
            .filter_map(|waiter| waiter.deadline)
            .min()
    }

    /// Resolves every expired approval `timed_out`; the turn continues as denied.
    pub(super) async fn on_approval_timeout(&mut self) -> Result<(), Error> {
        let now_instant = Instant::now();
        let expired: Vec<ApprovalId> = self
            .approvals
            .iter()
            .filter(|(_, waiter)| waiter.deadline.is_some_and(|at| at <= now_instant))
            .map(|(approval, _)| *approval)
            .collect();
        for approval in expired {
            let pending = self
                .session
                .state()
                .approval(approval)
                .is_some_and(|entry| entry.state == ApprovalState::Pending);
            if !pending {
                self.approvals.remove(&approval);
                continue;
            }
            let planned = self
                .session
                .time_out_approval(approval, now()?, &mut self.ids)
                .map_err(|source| Error::session(source, "approval timeout planning failed"))?;
            self.commit(planned).await?;
        }
        Ok(())
    }

    /// Resolves a pending approval the engine gave up on; an earlier answer stands.
    pub(super) async fn cancel_approval(
        &mut self,
        approval: ApprovalId,
        reason: ApprovalCancel,
    ) -> Result<(), Error> {
        let Some(row) = self.approval_row(approval).await? else {
            return Err(missing());
        };
        if row.resolution.is_some() {
            return Ok(());
        }
        // A shutdown reaches the engine as a Stop, but no one stopped the turn.
        let shut_down =
            !self.accepting && self.turn.as_ref().is_none_or(|child| child.stop.is_none());
        let mut builder = self.session.begin(now()?);
        builder
            .event(
                session::IdSource::event_id(&mut self.ids)
                    .map_err(|source| Error::session(source, "id minting failed"))?,
                work_queue::Actor::Master,
                session::ApprovalResolved {
                    approval_id: approval,
                    turn_id: row.turn_id,
                    tool_call_id: row.tool_call_id,
                    resolution: match reason {
                        ApprovalCancel::ParentAbort => ApprovalResolution::Interrupted,
                        ApprovalCancel::TurnHalt if shut_down => ApprovalResolution::Interrupted,
                        ApprovalCancel::TurnHalt => ApprovalResolution::CancelledByStop,
                    },
                    reason: None,
                },
            )
            .map_err(|source| Error::session(source, "approval cancellation rejected"))?;
        let planned = builder
            .finish()
            .map_err(|source| Error::session(source, "approval cancellation rejected"))?;
        self.commit(planned).await.map(drop)
    }

    /// Wakes the waiter of a committed resolution.
    pub(super) fn wake_approval(&mut self, resolved: &records::ApprovalResolved) {
        let Some(waiter) = self.approvals.remove(&resolved.approval_id) else {
            return;
        };
        if let Some(reply) = waiter.reply {
            let reason = resolved
                .reason
                .as_ref()
                .map(|reason| reason.as_str().to_owned());
            let _gone = reply.send(Ok(verdict(resolved.outcome, reason)));
        }
    }

    /// Forgets every wait: the turn ended and its approvals were resolved with it.
    pub(super) fn clear_approvals(&mut self) {
        self.approvals.clear();
    }

    /// Answers an approval; first writer wins.
    pub(super) async fn respond_approval(
        &mut self,
        request: RespondApprovalRequest,
    ) -> Result<ApprovalResponded, Error> {
        let RespondApprovalRequest {
            approval,
            decision,
            by,
            key,
        } = request;
        let digest = approval_digest(approval, &decision);
        let reference = match self.check_key(by, key, digest).await? {
            Seen::Replay(_) => return self.responded(approval, true).await,
            Seen::New(reference) => reference,
        };
        if matches!(decision, ApprovalDecision::Approve { .. })
            && self
                .session
                .state()
                .approval(approval)
                .is_some_and(|entry| entry.state == ApprovalState::Pending)
        {
            self.verify_approval_args(approval).await?;
        }
        let at = now()?;
        let outcome = IdempotencyOutcome::new(Vec::new())
            .map_err(|source| Error::session(source, "idempotency outcome rejected"))?;
        let record = IdempotencyRecord {
            reference,
            command_kind: session::CommandKindText::RespondApproval,
            digest,
            item_id: None,
            outcome,
            created_at: at,
        };
        let planned = self.session.respond_approval(
            approval,
            &decision,
            Attribution { by, at },
            Some(record),
            &mut self.ids,
        );
        match planned {
            Ok(planned) => {
                self.commit(planned).await?;
                self.responded(approval, false).await
            }
            Err(error) => match error.kind() {
                session::ErrorKind::Conflict {
                    current: ConflictCurrent::Approval(outcome),
                    ..
                } => Err(self.already_resolved(approval, Some(outcome)).await),
                session::ErrorKind::NotFound { .. } => {
                    Err(self.already_resolved(approval, None).await)
                }
                _ => Err(Error::session(error, "approval answer rejected")),
            },
        }
    }

    async fn verify_approval_args(&self, approval: ApprovalId) -> Result<(), Error> {
        let row = self.approval_row(approval).await?.ok_or_else(missing)?;
        let tool = self
            .read(
                self.db.tool_call(row.tool_call_id),
                "approval call read failed",
            )
            .await?
            .ok_or_else(corrupt_args)?;
        let bytes = match tool.args {
            ArgsContent::Inline(text) => text.as_str().as_bytes().to_vec(),
            ArgsContent::Blob { blob, .. } => timeout(
                self.config.parts().store_op_deadline,
                self.ports
                    .blobs
                    .read_prefix(&blob, agent::MAX_TOOL_ARGS_BYTES),
            )
            .await
            .map_err(|_elapsed| Error::timeout())??
            .ok_or_else(corrupt_args)?,
        };
        if bytes.len() as u64 != row.args_size || BlobDigest::of(&bytes) != row.args_digest {
            return Err(corrupt_args());
        }
        Ok(())
    }

    /// The answer as stored.
    async fn responded(
        &self,
        approval: ApprovalId,
        replayed: bool,
    ) -> Result<ApprovalResponded, Error> {
        let record = self.approval_row(approval).await?.ok_or_else(missing)?;
        match (record.resolution, record.resolved_by, record.resolved_seq) {
            (Some(resolution), Some(by), Some(resolved_seq)) => Ok(ApprovalResponded {
                approval,
                outcome: resolution.outcome(),
                by,
                resolved_seq,
                replayed,
            }),
            _ => Err(session_runtime_err!(
                Internal,
                "an answered approval has its resolution"
            )),
        }
    }

    /// `ApprovalResolved{outcome, by}` from the stored row; `NotFound` when absent.
    async fn already_resolved(
        &self,
        approval: ApprovalId,
        outcome: Option<ApprovalOutcome>,
    ) -> Error {
        let record = match self.approval_row(approval).await {
            Ok(record) => record,
            Err(error) => return error,
        };
        let outcome = outcome.or_else(|| {
            record
                .as_ref()
                .and_then(|record| record.resolution.map(ApprovalResolution::outcome))
        });
        match outcome {
            Some(outcome) => session_runtime_err!(
                ApprovalResolved {
                    outcome,
                    by: record.and_then(|record| record.resolved_by)
                },
                "approval is already resolved"
            ),
            None => missing(),
        }
    }

    pub(super) async fn approval_row(
        &self,
        approval: ApprovalId,
    ) -> Result<Option<ApprovalRecord>, Error> {
        self.read(self.db.approval(approval), "approval read failed")
            .await
    }
}

fn corrupt_args() -> Error {
    session_runtime_err!(
        Session {
            kind: session::ErrorKind::Corrupt {
                entity: session::SessionEntity::Approval,
                detail: "argument integrity failure"
            }
        },
        "approval argument integrity failed"
    )
}

fn missing() -> Error {
    session_runtime_err!(
        NotFound {
            entity: RuntimeEntity::Approval
        },
        "no such approval"
    )
}

fn verdict(outcome: ApprovalOutcome, reason: Option<String>) -> ApprovalVerdict {
    match outcome {
        ApprovalOutcome::Approved => ApprovalVerdict::Approved,
        ApprovalOutcome::Denied => ApprovalVerdict::Denied { reason },
        ApprovalOutcome::TimedOut => ApprovalVerdict::TimedOut,
        ApprovalOutcome::Interrupted => ApprovalVerdict::Interrupted,
        // Stop, restart and unknown outcomes all end the call without running it.
        _ => ApprovalVerdict::CancelledByStop,
    }
}
