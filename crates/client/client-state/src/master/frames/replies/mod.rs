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
    ClientEvent, IntentFailure, IntentStatus, PreconditionView, ProtocolViolation, RpcCode,
    RpcFailureDetail, SessionChange,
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
            body if header.kind == pending.expected => self.on_reply(ctx, pending, body),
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
            Purpose::Read(intent) => ctx.intent(intent, IntentStatus::Failed(failure)),
            Purpose::Outbox(intent) => {
                self.outbox.remove(intent);
                ctx.intent(intent, IntentStatus::Failed(failure));
            }
            Purpose::Ping | Purpose::Unsubscribe(_) => {}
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
                ctx.intent(intent, status);
            }
            (Purpose::Outbox(intent), body) => {
                // Already abandoned locally: the late answer changes nothing.
                if self.outbox.remove(intent).is_some() {
                    self.note_reply(ctx, &body);
                    let status = self.reply_status(body);
                    ctx.intent(intent, status);
                }
            }
            (Purpose::Pair | Purpose::Subscribe(_), _) => self.fail_connection(ctx, None),
        }
    }

    pub(super) fn reply_status(&self, body: ServerBody) -> IntentStatus {
        match reply(self.id, body) {
            Ok(view) => IntentStatus::Completed(view),
            Err(_) => IntentStatus::Failed(IntentFailure::MalformedResponse),
        }
    }

    /// A mutation's reply may precede the feed: rows appear at once.
    pub(super) fn note_reply(&mut self, ctx: &mut Ctx<'_>, body: &ServerBody) {
        match body {
            ServerBody::ProjectUpdated(updated) => {
                if let Ok(view) = project_view(self.id, updated.project.clone()) {
                    self.catalog.note_project(&view);
                    ctx.emit(ClientEvent::SessionListChanged { master: self.id });
                }
            }
            ServerBody::SessionUpdated(updated) => {
                if let Ok(view) = session_row(self.id, updated.session.clone()) {
                    self.catalog.note_session(&view);
                    ctx.emit(ClientEvent::SessionListChanged { master: self.id });
                }
            }
            _ => {}
        }
    }

    pub(super) fn on_rpc_error(&mut self, ctx: &mut Ctx<'_>, pending: Pending, error: &WireError) {
        let failure = rpc_failure(error);
        match pending.purpose {
            Purpose::Ping | Purpose::Unsubscribe(_) => {}
            Purpose::Pair => self.on_pair_failed(ctx, error),
            Purpose::Read(intent) => {
                let result = if failure.code == RpcCode::Timeout {
                    IntentFailure::Timeout
                } else {
                    IntentFailure::Rejected(failure)
                };
                ctx.intent(intent, IntentStatus::Failed(result));
            }
            Purpose::Outbox(intent) => self.on_outbox_error(ctx, intent, failure),
            Purpose::Subscribe(sub) => self.on_subscribe_error(ctx, sub, error),
        }
    }

    pub(super) fn on_outbox_error(
        &mut self,
        ctx: &mut Ctx<'_>,
        intent: crate::view::IntentId,
        failure: crate::view::RpcFailure,
    ) {
        if self.outbox.get(intent).is_none() {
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
                let delay = failure.retry_after_ms.map_or(delay, millis);
                self.outbox.mark_retry(intent, ctx.now + delay);
            }
            RpcCode::IdempotencyConflict | RpcCode::PreconditionFailed => {
                self.outbox.remove(intent);
                // A lost approval race is an outcome of its own, not a rebase.
                let failure = match failure.detail {
                    RpcFailureDetail::Precondition(PreconditionView::ApprovalResolved {
                        state,
                        by,
                    }) => IntentFailure::ApprovalResolved { state, by },
                    _ => IntentFailure::Conflict(failure),
                };
                ctx.intent(intent, IntentStatus::Failed(failure));
            }
            _ => {
                self.outbox.remove(intent);
                ctx.intent(
                    intent,
                    IntentStatus::Failed(IntentFailure::Rejected(failure)),
                );
            }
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
            model.note_status(
                crate::view::SessionStatus::from_code(status.get()),
                head_seq,
            );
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
                    ctx.emit(ClientEvent::Session {
                        session: Q::new(self.id, session),
                        change: SessionChange::ProjectionReset,
                    });
                }
                Target::SessionList => {
                    self.catalog = crate::catalog::CatalogProjection::default();
                }
                Target::Attention => self.attention.reset(),
            }
            return;
        }
        match failure.code {
            RpcCode::Busy | RpcCode::Timeout | RpcCode::Unavailable | RpcCode::Internal => {
                let delay = failure
                    .retry_after_ms
                    .map_or(ctx.config.backoff_max / 4, millis);
                self.subs.delay(target, ctx.now + delay);
            }
            _ => {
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
