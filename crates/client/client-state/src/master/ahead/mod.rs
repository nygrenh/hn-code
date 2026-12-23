//! Reads what waits beyond the verified head of sessions that are catching up.
use crate::prelude::*;

use id_base::SessionId;
use protocol::{
    ApprovalFilter, ClientBody, ListApprovals, MAX_SCRIPT_PAGE_BYTES, ReadOpenScript, ServerBody,
    SubId,
};

use super::{Ctx, MasterState};
use crate::correlation::Purpose;
use crate::session::{AheadRead, SessionModel};
use crate::view::{AttentionState, ClientEvent, IntentReply, SessionChange};
use crate::wire::{inbound::reply, script};

/// Most approvals one listing holds.
const LISTED: u16 = 64;

impl MasterState {
    /// Sends due overlay reads while `max_inflight` leaves room.
    pub(super) fn pump_ahead(&mut self, ctx: &mut Ctx<'_>, max_inflight: usize) {
        let due: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|(_, model)| model.ahead_due())
            .map(|(session, _)| *session)
            .collect();
        for session in due {
            if self.corr.inflight() >= max_inflight {
                return;
            }
            let Some((generation, read)) = self
                .sessions
                .get_mut(&session)
                .and_then(SessionModel::take_ahead)
            else {
                continue;
            };
            let body = match read {
                AheadRead::Approvals { .. } => ClientBody::ListApprovals(ListApprovals {
                    session_id: Some(session),
                    state: ApprovalFilter::Pending,
                    before: None,
                    limit: LISTED,
                }),
                AheadRead::Open => ClientBody::ReadOpenScript(ReadOpenScript {
                    session_id: session,
                    byte_limit: MAX_SCRIPT_PAGE_BYTES,
                }),
            };
            self.send_request(
                ctx,
                Purpose::Ahead {
                    session,
                    generation,
                    read,
                },
                SubId(0),
                ctx.config.request_deadline,
                body,
            );
        }
    }

    pub(super) fn on_ahead_reply(
        &mut self,
        ctx: &mut Ctx<'_>,
        session: SessionId,
        generation: u32,
        read: AheadRead,
        body: ServerBody,
    ) {
        let Some(model) = self.sessions.get_mut(&session) else {
            return;
        };
        match (read, body) {
            (AheadRead::Open, ServerBody::OpenScriptPage(page)) => {
                let Ok(open) = page.open.map(|open| script::open(*open)).transpose() else {
                    return model.ahead_failed(generation);
                };
                if !model.finish_ahead(generation) {
                    return;
                }
                model.ahead_open(open);
            }
            (AheadRead::Approvals { through }, body) => {
                let Ok(IntentReply::Approvals { approvals, next }) = reply(self.id, body) else {
                    return model.ahead_failed(generation);
                };
                if !model.finish_ahead(generation) {
                    return;
                }
                model.ahead_approvals(through, approvals, next);
            }
            (AheadRead::Open, _) => return model.ahead_failed(generation),
        }
        self.ahead_changed(ctx, session);
    }

    pub(super) fn ahead_failed(&mut self, session: SessionId, generation: u32) {
        if let Some(model) = self.sessions.get_mut(&session) {
            model.ahead_failed(generation);
        }
    }

    /// The attention feed may know of waiting or answered approvals before replay does.
    pub(super) fn ahead_attention(&mut self, ctx: &mut Ctx<'_>, session: SessionId) {
        let Some(model) = self.sessions.get_mut(&session) else {
            return;
        };
        let Some(entry) = self.attention.entry(session) else {
            return;
        };
        if let AttentionState::AwaitingApproval {
            approval, count, ..
        } = entry.state
        {
            model.expect_waiting(count, Some(approval));
        }
        if let Some(resolved) = entry.resolved {
            self.approval_answered(ctx, session, resolved.approval);
        }
    }

    /// An answer this client learned outside the chain.
    pub(super) fn approval_answered(
        &mut self,
        ctx: &mut Ctx<'_>,
        session: SessionId,
        approval: id_base::ApprovalId,
    ) {
        if let Some(model) = self.sessions.get_mut(&session)
            && model.close_approval(approval)
        {
            self.ahead_changed(ctx, session);
        }
    }

    fn ahead_changed(&self, ctx: &mut Ctx<'_>, session: SessionId) {
        ctx.emit(ClientEvent::Session {
            session: Q::new(self.id, session),
            change: SessionChange::Sync,
        });
    }
}
