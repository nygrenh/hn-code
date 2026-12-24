//! Correlated replies: each answers one pending request or nothing.
use crate::prelude::*;

use protocol::{
    Corr, FrameHeader, Kind, ServerBody, SubHead, SubId, SubscriptionErrorReason, WireError,
};

use super::{kind_name, millis};
use crate::correlation::{Pending, Purpose};
use crate::master::{Ctx, MasterState};
use crate::subscriptions::{SubLookup, Target};
use crate::view::{
    ClientEvent, IntentFailure, IntentReply, IntentStatus, PreconditionView, ProtocolViolation,
    RpcCode, RpcFailureDetail, SessionChange, SessionStatus,
};
use crate::wire::inbound::{project_view, reply, rpc_failure, session_row};

impl MasterState {
    pub(super) fn on_correlated(
        &mut self,
        ctx: &mut Ctx<'_>,
        header: FrameHeader,
        body: ServerBody,
    ) {
        if header.corr == Corr(0) {
            // An error about a frame of ours that was not a request.
            let violation = match &body {
                ServerBody::WireError(error) => {
                    ProtocolViolation::ConnectionError(rpc_failure(error))
                }
                _ => ProtocolViolation::UnexpectedCorr {
                    corr: 0,
                    kind: kind_name(header.kind),
                },
            };
            return self.violation(ctx, violation);
        }
        let Some(pending) = self.corr.take(header.corr) else {
            return self.violation(
                ctx,
                ProtocolViolation::UnexpectedCorr {
                    corr: header.corr.0,
                    kind: kind_name(header.kind),
                },
            );
        };
        match body {
            ServerBody::WireError(error) => self.on_rpc_error(ctx, pending, &error),
            body if header.kind == pending.expected => {
                if pending.bound.is_some_and(|read| {
                    !read.matches(&body)
                        || self
                            .sessions
                            .get(&read.session())
                            .is_some_and(|model| !model.matches_read_head(&body))
                }) {
                    self.fail_pending(ctx, pending, IntentFailure::MalformedResponse);
                } else {
                    self.on_reply(ctx, pending, body);
                }
            }
            _ => self.on_wrong_kind(ctx, header.corr, pending, header.kind),
        }
    }

    pub(super) fn on_wrong_kind(
        &mut self,
        ctx: &mut Ctx<'_>,
        corr: Corr,
        pending: Pending,
        actual: Kind,
    ) {
        let expected = kind_name(pending.expected);
        let actual = kind_name(actual);
        self.violation(
            ctx,
            ProtocolViolation::WrongKind {
                corr: corr.0,
                expected: expected.clone(),
                actual: actual.clone(),
            },
        );
        self.fail_pending(
            ctx,
            pending,
            IntentFailure::UnexpectedResponse { expected, actual },
        );
    }

    /// Ends a request that can never succeed; connection-level ones reconnect.
    pub(super) fn fail_pending(
        &mut self,
        ctx: &mut Ctx<'_>,
        pending: Pending,
        failure: IntentFailure,
    ) {
        match pending.purpose {
            Purpose::Read(intent) | Purpose::Direct(intent) => {
                ctx.intent(intent, IntentStatus::Failed(failure));
            }
            Purpose::Outbox(intent) => {
                let session = self
                    .outbox
                    .remove(intent)
                    .and_then(|entry| entry.mutation.session());
                ctx.intent(intent, IntentStatus::Failed(failure));
                self.outbox_changed(ctx, session);
            }
            Purpose::Ping | Purpose::Unsubscribe(_) => {}
            Purpose::Ahead {
                session,
                generation,
                ..
            } => self.ahead_failed(session, generation),
            Purpose::Subscribe(_) | Purpose::Pair => self.fail_connection(ctx, None),
        }
    }

    pub(super) fn on_reply(&mut self, ctx: &mut Ctx<'_>, pending: Pending, body: ServerBody) {
        match (pending.purpose, body) {
            (Purpose::Ping | Purpose::Unsubscribe(_), _) => {}
            (Purpose::Pair, ServerBody::Paired(paired)) => self.on_paired(ctx, paired),
            (Purpose::Subscribe(sub), ServerBody::Subscribed(subscribed)) => {
                self.on_subscribed(ctx, sub, subscribed.head);
            }
            (Purpose::Read(intent), body) => {
                let status = self.reply_status(body);
                self.note_detail(ctx, &status);
                ctx.intent(intent, status);
            }
            (Purpose::Direct(intent), body) => {
                self.note_reply(ctx, None, &body);
                let status = self.reply_status(body);
                ctx.intent(intent, status);
            }
            (Purpose::Outbox(intent), body) => self.on_outbox_reply(ctx, intent, body),
            (
                Purpose::Ahead {
                    session,
                    generation,
                    read,
                },
                body,
            ) => self.on_ahead_reply(ctx, session, generation, read, body),
            (Purpose::Pair | Purpose::Subscribe(_), _) => self.fail_connection(ctx, None),
        }
    }

    /// An open session learns from its detail where its scratch folder is.
    fn note_detail(&mut self, ctx: &mut Ctx<'_>, status: &IntentStatus) {
        if let IntentStatus::Completed(IntentReply::SessionDetail(detail)) = status
            && let Some(model) = self.sessions.get_mut(detail.row.id.id())
            && model.set_scratch_root(detail.scratch_root.as_ref())
        {
            ctx.emit(ClientEvent::Session {
                session: detail.row.id,
                change: SessionChange::Metadata,
            });
        }
    }

    pub(in crate::master) fn reply_status(&self, body: ServerBody) -> IntentStatus {
        match reply(self.id, body) {
            Ok(view) => IntentStatus::Completed(view),
            Err(_) => IntentStatus::Failed(IntentFailure::MalformedResponse),
        }
    }

    /// A mutation's reply may precede the feed: rows appear at once. `session`
    /// names the session of the outbox entry it answers.
    pub(in crate::master) fn note_reply(
        &mut self,
        ctx: &mut Ctx<'_>,
        session: Option<id_base::SessionId>,
        body: &ServerBody,
    ) {
        match body {
            ServerBody::ProjectUpdated(updated) => {
                if let Ok(view) = project_view(self.id, updated.project.clone()) {
                    self.catalog.note_project(&view);
                    ctx.emit(ClientEvent::SessionListChanged { master: self.id });
                }
            }
            ServerBody::SessionUpdated(updated) => {
                if let Ok(view) = session_row(self.id, updated.session.clone()) {
                    // A session-scoped change of ours is the newest row; a create only adds.
                    if session.is_some() {
                        self.catalog.replace_session(view);
                    } else {
                        self.catalog.note_session(&view);
                    }
                    ctx.emit(ClientEvent::SessionListChanged { master: self.id });
                }
            }
            ServerBody::SessionDeleted(deleted) => {
                self.catalog.remove_session(deleted.session_id);
                ctx.emit(ClientEvent::SessionListChanged { master: self.id });
            }
            ServerBody::ApprovalResponded(responded) => {
                if let Some(session) = session {
                    self.approval_answered(ctx, session, responded.approval_id);
                }
            }
            ServerBody::Enqueued(protocol::Enqueued {
                item,
                queue_change_seq,
                ..
            })
            | ServerBody::QueueItemEdited(protocol::QueueItemEdited {
                item,
                queue_change_seq,
                ..
            }) => {
                if let Some(model) = session.and_then(|session| self.queues.get_mut(&session)) {
                    model.note_reply(self.id, item.clone(), *queue_change_seq);
                }
            }
            _ => {}
        }
    }

    pub(super) fn on_rpc_error(&mut self, ctx: &mut Ctx<'_>, pending: Pending, error: &WireError) {
        let failure = rpc_failure(error);
        match pending.purpose {
            Purpose::Ping | Purpose::Unsubscribe(_) => {}
            Purpose::Ahead {
                session,
                generation,
                ..
            } => self.ahead_failed(session, generation),
            Purpose::Pair => self.on_pair_failed(ctx, error),
            Purpose::Read(intent) => {
                let result = if failure.code == RpcCode::Timeout {
                    IntentFailure::Timeout
                } else {
                    IntentFailure::Rejected(failure)
                };
                ctx.intent(intent, IntentStatus::Failed(result));
            }
            // Sent once: a timeout leaves the outcome unknown and the caller decides.
            Purpose::Direct(intent) => {
                let result = match failure.code {
                    RpcCode::Timeout => IntentFailure::Timeout,
                    RpcCode::PreconditionFailed => IntentFailure::Conflict(failure),
                    RpcCode::IdempotencyConflict => IntentFailure::IdempotencyConflict(failure),
                    RpcCode::InvalidRequest
                    | RpcCode::InvalidFrame
                    | RpcCode::UnsupportedMessage
                    | RpcCode::PairingRequired
                    | RpcCode::Unauthorized
                    | RpcCode::NotFound
                    | RpcCode::ResourceLimit
                    | RpcCode::Busy
                    | RpcCode::Unavailable
                    | RpcCode::SubscriptionError
                    | RpcCode::Cancelled
                    | RpcCode::Internal
                    | RpcCode::Unknown(_) => IntentFailure::Rejected(failure),
                };
                ctx.intent(intent, IntentStatus::Failed(result));
            }
            Purpose::Outbox(intent) => self.on_outbox_error(ctx, intent, failure),
            Purpose::Subscribe(sub) => self.on_subscribe_error(ctx, sub, error),
        }
    }

    pub(super) fn on_subscribed(&mut self, ctx: &mut Ctx<'_>, sub: SubId, head: SubHead) {
        let SubLookup::Active(Target::Session(session)) = self.subs.lookup(sub) else {
            return;
        };
        if let (
            Some(model),
            SubHead::Session {
                head_seq, status, ..
            },
        ) = (self.sessions.get_mut(&session), head)
        {
            let status = SessionStatus::from_code(status.get());
            model.note_status(status, head_seq);
            if status == SessionStatus::AwaitingApproval {
                model.expect_some_waiting();
            }
            let waiting = model.view().server_pending_approvals;
            model.expect_running(status, waiting);
            self.ahead_attention(ctx, session);
            ctx.emit(ClientEvent::Session {
                session: Q::new(self.id, session),
                change: SessionChange::Sync,
            });
        }
    }

    pub(super) fn on_subscribe_error(&mut self, ctx: &mut Ctx<'_>, sub: SubId, error: &WireError) {
        let Some(target) = self.subs.drop_sub(sub) else {
            return;
        };
        let session = match target {
            Target::Session(session) => Some(session),
            Target::Queue(queue) => {
                self.detach_queue(ctx, queue);
                None
            }
            Target::SessionList | Target::Attention => None,
        };
        if let Some(session) = session {
            self.detach_session(ctx, session);
        }
        let failure = rpc_failure(error);
        let detail = error.detail().ok().flatten();
        if let Some(protocol::ErrorDetail::SubscriptionError { reason }) = &detail
            && *reason == SubscriptionErrorReason::CURSOR_MISMATCH
        {
            // The server's log disagrees with ours: drop the projection, replay from 1.
            match target {
                Target::Session(session) => {
                    self.sessions.remove(&session);
                    self.drop_cached_session(ctx, session);
                    ctx.emit(ClientEvent::Session {
                        session: Q::new(self.id, session),
                        change: SessionChange::ProjectionReset,
                    });
                }
                Target::SessionList => self.catalog.reset(),
                Target::Attention => self.attention.reset(),
                Target::Queue(queue) => {
                    if let Some(model) = self.queues.get_mut(&queue) {
                        model.reset();
                    }
                }
            }
            return;
        }
        self.fail_feed(target, IntentFailure::Rejected(failure.clone()));
        match failure.code {
            RpcCode::Busy | RpcCode::Timeout | RpcCode::Unavailable | RpcCode::Internal => {
                let delay = failure
                    .retry_after_ms
                    .map_or(ctx.config.backoff_max / 4, millis);
                self.subs.delay(target, ctx.now + delay);
            }
            RpcCode::InvalidRequest
            | RpcCode::InvalidFrame
            | RpcCode::UnsupportedMessage
            | RpcCode::PairingRequired
            | RpcCode::Unauthorized
            | RpcCode::NotFound
            | RpcCode::PreconditionFailed
            | RpcCode::IdempotencyConflict
            | RpcCode::ResourceLimit
            | RpcCode::SubscriptionError
            | RpcCode::Cancelled
            | RpcCode::Unknown(_) => {
                self.subs.unwant(target);
                match session {
                    Some(session) => ctx.emit(ClientEvent::SessionGone {
                        session: Q::new(self.id, session),
                    }),
                    None => self.violation(ctx, ProtocolViolation::ConnectionError(failure)),
                }
            }
        }
    }
}
