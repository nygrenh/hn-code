//! Intent handling: local checks, the outbox, reads and session opens.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{ClientBody, Corr, SubId, Unsubscribe, Validate};

use super::{Ctx, MasterState};
use crate::correlation::Purpose;
use crate::machine::ConnectionId;
use crate::session::SessionModel;
use crate::subscriptions::{Target, Wanted};
use crate::view::{
    DeltaPreference, FollowMode, Intent, IntentFailure, IntentId, IntentReply, IntentStatus,
    MasterPhase, Mutation, ReadRequest,
};
use crate::wire::intent_out::{mutation_body, read_body};

/// The field a failed bound names, for a body that never leaves the client.
fn check_bounds(body: &ClientBody) -> Result<(), IntentFailure> {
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
    pub(crate) fn on_intent(&mut self, ctx: &mut Ctx<'_>, id: IntentId, intent: Intent) {
        match intent {
            Intent::Connect(_) => {
                if self.phase.is_terminal() {
                    ctx.intent(id, IntentStatus::Failed(IntentFailure::MasterUnavailable));
                } else {
                    self.connect(ctx);
                    ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
                }
            }
            Intent::Disconnect(_) => {
                self.disconnect(ctx);
                ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
            }
            Intent::Pair { ticket, .. } => {
                self.ticket = Some(ticket);
                if self.phase == MasterPhase::PairingRequired {
                    if self.conn.is_some() {
                        self.send_pair(ctx);
                    } else {
                        self.set_phase(ctx, MasterPhase::Disconnected);
                        self.connect(ctx);
                    }
                } else if self.phase == MasterPhase::Disconnected {
                    self.connect(ctx);
                }
                ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
            }
            Intent::Mutate(mutation) => self.on_mutation(ctx, id, mutation),
            Intent::Read(read) => self.on_read(ctx, id, read),
            Intent::OpenSession {
                session,
                deltas,
                follow,
            } => {
                let session = *session.id();
                // Opening again after a failed verification starts over from the log.
                if self
                    .sessions
                    .get(&session)
                    .is_some_and(SessionModel::integrity_failed)
                {
                    self.sessions.remove(&session);
                }
                self.sessions
                    .entry(session)
                    .or_insert_with(|| SessionModel::new(self.id, session));
                self.subs
                    .want(Target::Session(session), Wanted::new(deltas, follow));
                ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
                self.pump(ctx);
            }
            Intent::CloseSession(session) => {
                let session = *session.id();
                self.subs.unwant(Target::Session(session));
                self.send_unsubscribe(ctx, Target::Session(session));
                self.sessions.remove(&session);
                ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
            }
            Intent::SubscribeAttention(_) => {
                // Wanting it again keeps the running subscription and its cursor.
                if !self.subs.is_wanted(Target::Attention) {
                    self.subs.want(
                        Target::Attention,
                        Wanted::new(DeltaPreference::Off, FollowMode::Live),
                    );
                }
                ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
                self.pump(ctx);
            }
            Intent::UnsubscribeAttention(_) => {
                self.subs.unwant(Target::Attention);
                self.send_unsubscribe(ctx, Target::Attention);
                ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
            }
        }
    }

    fn on_mutation(&mut self, ctx: &mut Ctx<'_>, id: IntentId, mutation: Mutation) {
        if self.phase.is_terminal() {
            ctx.intent(id, IntentStatus::Failed(IntentFailure::MasterUnavailable));
            return;
        }
        if self.outbox.is_full() {
            ctx.intent(id, IntentStatus::Failed(IntentFailure::OutboxFull));
            return;
        }
        let Ok(key) = ctx.entropy.idempotency_key() else {
            ctx.intent(id, IntentStatus::Failed(IntentFailure::EntropyUnavailable));
            return;
        };
        if let Err(failure) = mutation_body(&mutation, key).and_then(|body| check_bounds(&body)) {
            ctx.intent(id, IntentStatus::Failed(failure));
            return;
        }
        self.outbox.push(id, key, mutation, ctx.now);
        ctx.intent(id, IntentStatus::Queued);
        self.pump(ctx);
    }

    fn on_read(&mut self, ctx: &mut Ctx<'_>, id: IntentId, read: ReadRequest) {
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
        let deadline = match read {
            ReadRequest::ReadBlob { .. } => ctx.config.blob_deadline,
            _ => ctx.config.request_deadline,
        };
        let body = read_body(read);
        if let Err(failure) = check_bounds(&body) {
            ctx.intent(id, IntentStatus::Failed(failure));
            return;
        }
        self.send_request(ctx, Purpose::Read(id), SubId(0), deadline, body);
    }

    /// Tells the master we no longer want `target`; late frames are ignored as stale.
    pub(super) fn send_unsubscribe(&mut self, ctx: &mut Ctx<'_>, target: Target) {
        let Some(sub) = self.subs.sub_of(target) else {
            return;
        };
        self.subs.drop_sub(sub);
        if self.phase == MasterPhase::Ready {
            self.send_request(
                ctx,
                Purpose::Unsubscribe(sub),
                SubId(0),
                ctx.config.request_deadline,
                ClientBody::Unsubscribe(Unsubscribe { target_sub: sub }),
            );
        }
    }

    /// The runtime could not encode a frame: fail its request instead of hanging.
    pub(crate) fn on_encode_failed(&mut self, ctx: &mut Ctx<'_>, conn: ConnectionId, corr: Corr) {
        if self.conn != Some(conn) {
            return;
        }
        let Some(pending) = self.corr.take(corr) else {
            return;
        };
        match pending.purpose {
            Purpose::Read(intent) => {
                ctx.intent(intent, IntentStatus::Failed(IntentFailure::TooLarge));
            }
            Purpose::Outbox(intent) => {
                self.outbox.remove(intent);
                ctx.intent(intent, IntentStatus::Failed(IntentFailure::TooLarge));
            }
            Purpose::Ping | Purpose::Pair | Purpose::Subscribe(_) | Purpose::Unsubscribe(_) => {
                self.fail_connection(ctx, None);
            }
        }
    }
}
