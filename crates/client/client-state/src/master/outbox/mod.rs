//! Changes: queueing, uploads of long text, replies, errors and conflicts.
use crate::prelude::*;

use id_base::{IdempotencyKey, SessionId};
use protocol::{ClientBody, Present, ServerBody, SubId, Validate};

use super::{Ctx, MasterState};
use crate::correlation::Purpose;
use crate::outbox::{Upload, needs_upload};
use crate::view::{
    ClientEvent, ConflictPolicy, ConflictResolution, IntentFailure, IntentId, IntentReply,
    IntentStatus, MAX_AUTO_REBASES, MasterPhase, Mutation, NotFoundEntity, OutboxState,
    PreconditionView, QueueMove, RpcCode, RpcFailure, RpcFailureDetail,
};
use crate::wire::intent_out::{intent_body, mutation_body};

/// The field a failed bound names, for a body that never leaves the client.
pub(super) fn check_bounds(body: &ClientBody) -> Result<(), IntentFailure> {
    body.validate().map_err(|error| {
        let field = match error.kind() {
            protocol::ErrorKind::Bound { field, .. } => field,
            _ => "body",
        };
        IntentFailure::InvalidRequest {
            field: field.to_owned(),
        }
    })
}

impl MasterState {
    /// Queues a change under the caller's key or a fresh one; one carrying a
    /// secret is sent once instead.
    pub(super) fn on_mutation(
        &mut self,
        ctx: &mut Ctx<'_>,
        id: IntentId,
        mutation: Mutation,
        caller_key: Option<IdempotencyKey>,
    ) {
        if self.phase.is_terminal() {
            ctx.intent(id, IntentStatus::Failed(IntentFailure::MasterUnavailable));
            return;
        }
        if let Err(failure) = self
            .check_locally(&mutation)
            .and_then(|()| caller_key.map_or(Ok(()), check_caller_key))
        {
            ctx.intent(id, IntentStatus::Failed(failure));
            return;
        }
        if mutation.sent_once() {
            return self.send_direct(ctx, id, &mutation, caller_key);
        }
        if self.outbox.is_full() {
            ctx.intent(id, IntentStatus::Failed(IntentFailure::OutboxFull));
            return;
        }
        let Some(key) = caller_key.or_else(|| ctx.entropy.idempotency_key().ok()) else {
            ctx.intent(id, IntentStatus::Failed(IntentFailure::EntropyUnavailable));
            return;
        };
        if let Err(failure) = intent_body(&mutation, key).and_then(|body| check_bounds(&body)) {
            ctx.intent(id, IntentStatus::Failed(failure));
            return;
        }
        let session = mutation.session();
        let stored = Self::stored_form(ctx, &mutation, key);
        self.outbox.push(id, key, mutation, ctx.now, stored);
        ctx.intent(id, IntentStatus::Queued);
        self.outbox_changed(ctx, session);
        self.pump(ctx);
    }

    /// Refusals provable locally: an unarchive at revision 0, or a move whose
    /// anchor is the item itself or sits in another lane.
    fn check_locally(&self, mutation: &Mutation) -> Result<(), IntentFailure> {
        // Revisions start at 1; the master refuses 0 as an invalid request.
        if let Mutation::UnarchiveProject {
            expected_revision: 0,
            ..
        } = mutation
        {
            return Err(IntentFailure::InvalidRequest {
                field: String::from("expected_revision"),
            });
        }
        let Mutation::MoveQueueItem {
            session,
            item,
            to: QueueMove::Before(anchor) | QueueMove::After(anchor),
            ..
        } = mutation
        else {
            return Ok(());
        };
        let to = || IntentFailure::InvalidRequest {
            field: String::from("to"),
        };
        if anchor == item {
            return Err(to());
        }
        let Some(queue) = self.queues.get(session.id()) else {
            return Ok(());
        };
        match (queue.item(*item), queue.item(*anchor)) {
            (Some(moved), Some(anchor))
                if (moved.lane, &moved.lane_key) != (anchor.lane, &anchor.lane_key) =>
            {
                Err(to())
            }
            _ => Ok(()),
        }
    }

    /// Sends a secret-bearing change once; the secret lives only in the frame.
    fn send_direct(
        &mut self,
        ctx: &mut Ctx<'_>,
        id: IntentId,
        mutation: &Mutation,
        caller_key: Option<IdempotencyKey>,
    ) {
        let Some(max_inflight) = self
            .negotiated
            .as_ref()
            .filter(|_| self.phase == MasterPhase::Ready)
            .map(|negotiated| usize::from(negotiated.limits.max_inflight))
        else {
            ctx.intent(id, IntentStatus::Failed(IntentFailure::NotConnected));
            return;
        };
        if self.corr.inflight() >= max_inflight {
            ctx.intent(id, IntentStatus::Failed(IntentFailure::Busy));
            return;
        }
        let Some(key) = caller_key.or_else(|| ctx.entropy.idempotency_key().ok()) else {
            ctx.intent(id, IntentStatus::Failed(IntentFailure::EntropyUnavailable));
            return;
        };
        let body = match mutation_body(mutation, key, None)
            .and_then(|body| check_bounds(&body).map(|()| body))
        {
            Ok(body) => body,
            Err(failure) => {
                ctx.intent(id, IntentStatus::Failed(failure));
                return;
            }
        };
        let deadline = ctx.config.request_deadline;
        self.send_request(ctx, Purpose::Direct(id), SubId(0), deadline, body);
    }

    /// The next request of an entry: an upload step, or the change itself with
    /// its text inline or as the uploaded blob.
    pub(super) fn entry_body(
        &mut self,
        ctx: &mut Ctx<'_>,
        intent: IntentId,
    ) -> Option<Result<ClientBody, IntentFailure>> {
        let (limits, codec) = self
            .negotiated
            .as_ref()
            .map(|negotiated| (negotiated.limits, negotiated.codec))?;
        let entry = self.outbox.get_mut(intent)?;
        let session = entry.mutation.session();
        if let (Some(text), Some(session)) = (entry.mutation.text(), session) {
            if entry.upload.is_none() && needs_upload(text, &limits, codec) {
                let Ok(key) = ctx.entropy.idempotency_key() else {
                    return Some(Err(IntentFailure::EntropyUnavailable));
                };
                entry.upload = Some(Upload::new(text, key));
            }
            let chunk = usize::try_from(limits.max_blob_chunk).unwrap_or(usize::MAX);
            if let Some(body) = entry
                .upload
                .as_ref()
                .and_then(|upload| upload.request(session, text, chunk))
            {
                return Some(Ok(body));
            }
        }
        let blob = entry.upload.as_ref().and_then(Upload::stored);
        Some(mutation_body(&entry.mutation, entry.key, blob))
    }

    /// A success answer to an entry: an upload step moves it on, anything else ends it.
    pub(super) fn on_outbox_reply(
        &mut self,
        ctx: &mut Ctx<'_>,
        intent: IntentId,
        body: ServerBody,
    ) {
        let Some(entry) = self.outbox.get_mut(intent) else {
            // Already abandoned locally: the late answer changes nothing.
            return;
        };
        let session = entry.mutation.session();
        let step = match (&mut entry.upload, body) {
            (Some(upload), ServerBody::PutBlobReady(ready)) => {
                upload.ready(
                    ready.upload_id,
                    ready.received,
                    ready.already_present == Present::Yes,
                );
                Ok(())
            }
            (Some(upload), ServerBody::PutBlobAck(ack)) => {
                upload.acked(ack.upload_id, ack.received);
                Ok(())
            }
            (Some(upload), ServerBody::BlobStored(stored)) => upload.finished(stored.blob),
            (_, body) => {
                self.outbox.remove(intent);
                self.note_reply(ctx, session, &body);
                let status = self.reply_status(body);
                ctx.intent(intent, status);
                self.outbox_changed(ctx, session);
                return;
            }
        };
        match step {
            Ok(()) => self.outbox.mark_step_done(intent),
            Err(_fault) => self.fail_entry(ctx, intent, IntentFailure::UploadFailed),
        }
        self.outbox_changed(ctx, session);
    }

    fn fail_entry(&mut self, ctx: &mut Ctx<'_>, intent: IntentId, failure: IntentFailure) {
        let session = self
            .outbox
            .remove(intent)
            .and_then(|entry| entry.mutation.session());
        ctx.intent(intent, IntentStatus::Failed(failure));
        self.outbox_changed(ctx, session);
    }

    /// An RPC error answering an entry. Upload errors are handled first.
    pub(super) fn on_outbox_error(
        &mut self,
        ctx: &mut Ctx<'_>,
        intent: IntentId,
        failure: RpcFailure,
    ) {
        let Some(entry) = self.outbox.get(intent) else {
            return;
        };
        let uploading = entry.upload.as_ref().is_some_and(Upload::in_progress);
        let revisioned = entry.mutation.expected_revision().is_some();
        if uploading && self.on_upload_error(ctx, intent, &failure) {
            return;
        }
        let delay = self.outbox.retry_delay(intent, ctx.config.backoff_max);
        match failure.code {
            // Outcome unknown: the same key resolves it (S3-2 §3.0).
            RpcCode::Timeout => {
                self.outbox.mark_uncertain(intent, Some(ctx.now + delay));
                ctx.intent(intent, IntentStatus::Uncertain);
            }
            // Refused before anything was recorded: try again as told.
            RpcCode::Busy => {
                let delay = failure.retry_after_ms.map_or(delay, super::frames::millis);
                self.outbox.mark_retry(intent, ctx.now + delay);
            }
            RpcCode::PreconditionFailed
                if revisioned
                    && matches!(
                        failure.detail,
                        RpcFailureDetail::Precondition(PreconditionView::Revision(_))
                    ) =>
            {
                self.on_conflict(ctx, intent, failure);
            }
            RpcCode::IdempotencyConflict => {
                self.fail_entry(ctx, intent, IntentFailure::IdempotencyConflict(failure));
            }
            RpcCode::PreconditionFailed => {
                // A lost approval race is an outcome of its own, not a rebase.
                if let RpcFailureDetail::Precondition(PreconditionView::ApprovalResolved { .. }) =
                    failure.detail
                    && let Some(Mutation::RespondApproval {
                        session, approval, ..
                    }) = self.outbox.get(intent).map(|entry| &entry.mutation)
                {
                    let (session, approval) = (*session.id(), *approval);
                    self.approval_answered(ctx, session, approval);
                }
                let failure = match failure.detail {
                    RpcFailureDetail::Precondition(PreconditionView::ApprovalResolved {
                        state,
                        by,
                    }) => IntentFailure::ApprovalResolved { state, by },
                    RpcFailureDetail::Precondition(PreconditionView::PlanRefused(refusal)) => {
                        IntentFailure::PlanRefused(refusal)
                    }
                    RpcFailureDetail::Precondition(PreconditionView::ChoiceClosed(end)) => {
                        IntentFailure::ChoiceClosed(end)
                    }
                    RpcFailureDetail::None
                    | RpcFailureDetail::Field(_)
                    | RpcFailureDetail::Folder(_)
                    | RpcFailureDetail::Scratch(_)
                    | RpcFailureDetail::NotFound(_)
                    | RpcFailureDetail::Precondition(PreconditionView::Revision(_))
                    | RpcFailureDetail::Precondition(PreconditionView::SessionBusy(_))
                    | RpcFailureDetail::Precondition(PreconditionView::Archived)
                    | RpcFailureDetail::Precondition(PreconditionView::ProjectArchived)
                    | RpcFailureDetail::Precondition(PreconditionView::AlreadyRegistered(_))
                    | RpcFailureDetail::Precondition(PreconditionView::NameTaken)
                    | RpcFailureDetail::Precondition(PreconditionView::InUse(_))
                    | RpcFailureDetail::Precondition(PreconditionView::ItemState(_))
                    | RpcFailureDetail::Precondition(PreconditionView::UploadOffset(_))
                    | RpcFailureDetail::Precondition(PreconditionView::UploadIncomplete)
                    | RpcFailureDetail::Precondition(PreconditionView::LaneMismatch)
                    | RpcFailureDetail::Precondition(PreconditionView::ActiveSessions(_))
                    | RpcFailureDetail::Precondition(PreconditionView::LastDevice)
                    | RpcFailureDetail::Precondition(PreconditionView::InviteConsumed)
                    | RpcFailureDetail::Precondition(PreconditionView::CaptureRunning)
                    | RpcFailureDetail::Precondition(PreconditionView::Environment(_))
                    | RpcFailureDetail::Precondition(PreconditionView::Other) => {
                        IntentFailure::Conflict(failure)
                    }
                };
                self.fail_entry(ctx, intent, failure);
            }
            RpcCode::InvalidRequest
            | RpcCode::InvalidFrame
            | RpcCode::UnsupportedMessage
            | RpcCode::PairingRequired
            | RpcCode::Unauthorized
            | RpcCode::NotFound
            | RpcCode::ResourceLimit
            | RpcCode::Unavailable
            | RpcCode::SubscriptionError
            | RpcCode::Cancelled
            | RpcCode::Internal
            | RpcCode::Unknown(_) => self.fail_entry(ctx, intent, IntentFailure::Rejected(failure)),
        }
    }

    /// Upload-specific refusals; `false` leaves the error to the general rules.
    fn on_upload_error(
        &mut self,
        ctx: &mut Ctx<'_>,
        intent: IntentId,
        failure: &RpcFailure,
    ) -> bool {
        let restart_key = matches!(
            (&failure.code, &failure.detail),
            (
                RpcCode::NotFound,
                RpcFailureDetail::NotFound(NotFoundEntity::Upload)
            )
        )
        .then(|| ctx.entropy.idempotency_key());
        let Some(upload) = self
            .outbox
            .get_mut(intent)
            .and_then(|entry| entry.upload.as_mut())
        else {
            return false;
        };
        let outcome = match failure.code {
            RpcCode::PreconditionFailed => {
                match failure.detail {
                    RpcFailureDetail::Precondition(PreconditionView::UploadOffset(received)) => {
                        upload.resync(received);
                    }
                    RpcFailureDetail::Precondition(PreconditionView::UploadIncomplete) => {
                        upload.resume();
                    }
                    RpcFailureDetail::None
                    | RpcFailureDetail::Field(_)
                    | RpcFailureDetail::Folder(_)
                    | RpcFailureDetail::Scratch(_)
                    | RpcFailureDetail::NotFound(_)
                    | RpcFailureDetail::Precondition(PreconditionView::Revision(_))
                    | RpcFailureDetail::Precondition(PreconditionView::SessionBusy(_))
                    | RpcFailureDetail::Precondition(PreconditionView::Archived)
                    | RpcFailureDetail::Precondition(PreconditionView::ProjectArchived)
                    | RpcFailureDetail::Precondition(PreconditionView::AlreadyRegistered(_))
                    | RpcFailureDetail::Precondition(PreconditionView::NameTaken)
                    | RpcFailureDetail::Precondition(PreconditionView::InUse(_))
                    | RpcFailureDetail::Precondition(PreconditionView::ApprovalResolved {
                        ..
                    })
                    | RpcFailureDetail::Precondition(PreconditionView::PlanRefused(_))
                    | RpcFailureDetail::Precondition(PreconditionView::ChoiceClosed(_))
                    | RpcFailureDetail::Precondition(PreconditionView::ItemState(_))
                    | RpcFailureDetail::Precondition(PreconditionView::LaneMismatch)
                    | RpcFailureDetail::Precondition(PreconditionView::ActiveSessions(_))
                    | RpcFailureDetail::Precondition(PreconditionView::LastDevice)
                    | RpcFailureDetail::Precondition(PreconditionView::InviteConsumed)
                    | RpcFailureDetail::Precondition(PreconditionView::CaptureRunning)
                    | RpcFailureDetail::Precondition(PreconditionView::Environment(_))
                    | RpcFailureDetail::Precondition(PreconditionView::Other) => return false,
                }
                Ok(())
            }
            // Expired or unknown: a fresh key, since the old one replays the dead upload.
            RpcCode::NotFound => match restart_key {
                Some(Ok(key)) => upload
                    .restart(key)
                    .map_err(|_fault| IntentFailure::UploadFailed),
                Some(Err(_)) => Err(IntentFailure::EntropyUnavailable),
                None => return false,
            },
            // The master discarded the upload: the bytes we sent are not the ones we hashed.
            RpcCode::InvalidRequest => Err(IntentFailure::UploadFailed),
            RpcCode::InvalidFrame
            | RpcCode::UnsupportedMessage
            | RpcCode::PairingRequired
            | RpcCode::Unauthorized
            | RpcCode::IdempotencyConflict
            | RpcCode::ResourceLimit
            | RpcCode::Busy
            | RpcCode::Unavailable
            | RpcCode::SubscriptionError
            | RpcCode::Cancelled
            | RpcCode::Timeout
            | RpcCode::Internal
            | RpcCode::Unknown(_) => return false,
        };
        match outcome {
            Ok(()) => self.outbox.mark_step_done(intent),
            Err(failure) => self.fail_entry(ctx, intent, failure),
        }
        true
    }

    /// A stale revision: hold, rebase or drop, as the policy says.
    fn on_conflict(&mut self, ctx: &mut Ctx<'_>, intent: IntentId, failure: RpcFailure) {
        let rebases = self.outbox.get(intent).map_or(0, |entry| entry.rebases());
        match ctx.config.conflict_policy {
            ConflictPolicy::Discard => {
                self.fail_entry(ctx, intent, IntentFailure::Conflict(failure));
            }
            ConflictPolicy::Rebase if rebases < MAX_AUTO_REBASES => {
                let current = conflict_revision(&failure);
                self.outbox.mark_conflict(intent, failure);
                if self.rebase_entry(ctx, intent, current) {
                    ctx.intent(intent, IntentStatus::Queued);
                }
            }
            ConflictPolicy::Ask | ConflictPolicy::Rebase => {
                let session = self
                    .outbox
                    .get(intent)
                    .and_then(|entry| entry.mutation.session());
                self.outbox.mark_conflict(intent, failure.clone());
                ctx.intent(intent, IntentStatus::Conflict(failure));
                self.outbox_changed(ctx, session);
            }
        }
    }

    /// Re-issues a held change against the newest revision this client knows.
    fn rebase_entry(&mut self, ctx: &mut Ctx<'_>, intent: IntentId, reported: Option<u32>) -> bool {
        let Some(entry) = self.outbox.get(intent) else {
            return false;
        };
        let session = entry.mutation.session();
        let projected = entry.mutation.target_item().and_then(|item| {
            session
                .and_then(|session| self.queues.get(&session))
                .and_then(|queue| queue.item(item))
                .map(|item| item.revision)
        });
        let Some(revision) = reported.max(projected) else {
            return false;
        };
        let Ok(key) = ctx.entropy.idempotency_key() else {
            self.fail_entry(ctx, intent, IntentFailure::EntropyUnavailable);
            return false;
        };
        let rebased = self
            .outbox
            .rebase(intent, key, revision, crate::outbox::encode_payload);
        self.outbox_changed(ctx, session);
        rebased
    }

    /// The embedder's answer to a held conflict.
    pub(super) fn resolve_conflict(
        &mut self,
        ctx: &mut Ctx<'_>,
        id: IntentId,
        intent: IntentId,
        resolution: ConflictResolution,
    ) {
        let Some(failure) = self
            .outbox
            .get(intent)
            .filter(|entry| entry.state() == OutboxState::Conflict)
            .and_then(|entry| entry.conflict().cloned())
        else {
            ctx.intent(
                id,
                IntentStatus::Failed(IntentFailure::InvalidRequest {
                    field: String::from("intent"),
                }),
            );
            return;
        };
        match resolution {
            ConflictResolution::Rebase => {
                if self.rebase_entry(ctx, intent, conflict_revision(&failure)) {
                    ctx.intent(intent, IntentStatus::Queued);
                    ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
                    self.pump(ctx);
                } else if self.outbox.get(intent).is_some() {
                    ctx.intent(
                        id,
                        IntentStatus::Failed(IntentFailure::InvalidRequest {
                            field: String::from("revision"),
                        }),
                    );
                } else {
                    ctx.intent(id, IntentStatus::Failed(IntentFailure::EntropyUnavailable));
                }
            }
            ConflictResolution::Discard => {
                self.fail_entry(ctx, intent, IntentFailure::Discarded);
                ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
            }
        }
    }

    /// Tells a followed queue that its overlay changed.
    pub(super) fn outbox_changed(&self, ctx: &mut Ctx<'_>, session: Option<SessionId>) {
        if let Some(session) = session.filter(|session| self.queues.contains_key(session)) {
            ctx.emit(ClientEvent::QueueChanged {
                session: Q::new(self.id, session),
            });
        }
    }

    /// An encode failure ends a change that can never fit.
    pub(super) fn too_large(&mut self, ctx: &mut Ctx<'_>, intent: IntentId) {
        self.fail_entry(ctx, intent, IntentFailure::TooLarge);
    }
}

/// A caller key must be a UUIDv4 (RFC 9562 version and variant bits), like the
/// keys this client generates.
fn check_caller_key(key: IdempotencyKey) -> Result<(), IntentFailure> {
    if key.is_v4() {
        Ok(())
    } else {
        Err(IntentFailure::InvalidRequest {
            field: String::from("idempotency_key"),
        })
    }
}

/// The current revision a conflict reports, when it does.
const fn conflict_revision(failure: &RpcFailure) -> Option<u32> {
    match failure.detail {
        RpcFailureDetail::Precondition(PreconditionView::Revision(current)) => Some(current),
        RpcFailureDetail::None
        | RpcFailureDetail::Field(_)
        | RpcFailureDetail::Folder(_)
        | RpcFailureDetail::Scratch(_)
        | RpcFailureDetail::NotFound(_)
        | RpcFailureDetail::Precondition(PreconditionView::SessionBusy(_))
        | RpcFailureDetail::Precondition(PreconditionView::Archived)
        | RpcFailureDetail::Precondition(PreconditionView::ProjectArchived)
        | RpcFailureDetail::Precondition(PreconditionView::AlreadyRegistered(_))
        | RpcFailureDetail::Precondition(PreconditionView::NameTaken)
        | RpcFailureDetail::Precondition(PreconditionView::InUse(_))
        | RpcFailureDetail::Precondition(PreconditionView::ApprovalResolved { .. })
        | RpcFailureDetail::Precondition(PreconditionView::PlanRefused(_))
        | RpcFailureDetail::Precondition(PreconditionView::ChoiceClosed(_))
        | RpcFailureDetail::Precondition(PreconditionView::ItemState(_))
        | RpcFailureDetail::Precondition(PreconditionView::UploadOffset(_))
        | RpcFailureDetail::Precondition(PreconditionView::UploadIncomplete)
        | RpcFailureDetail::Precondition(PreconditionView::LaneMismatch)
        | RpcFailureDetail::Precondition(PreconditionView::ActiveSessions(_))
        | RpcFailureDetail::Precondition(PreconditionView::LastDevice)
        | RpcFailureDetail::Precondition(PreconditionView::InviteConsumed)
        | RpcFailureDetail::Precondition(PreconditionView::CaptureRunning)
        | RpcFailureDetail::Precondition(PreconditionView::Environment(_))
        | RpcFailureDetail::Precondition(PreconditionView::Other) => None,
    }
}
