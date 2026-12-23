//! Sends what is due: subscriptions from their cursors, then the outbox.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use protocol::{
    Archived, AttentionCursor, Capability, ClientBody, FeedCursor, SubId, SubscribeAttention,
    SubscribeSession, SubscribeSessionList,
};

use super::{Ctx, MasterState};
use crate::correlation::Purpose;
use crate::session::SessionModel;
use crate::subscriptions::{Target, Wanted};
use crate::view::{DeltaPreference, FollowMode, IntentStatus, MasterPhase};

impl MasterState {
    /// Sends what is due: subscriptions from their cursors, then the outbox.
    pub(in crate::master) fn pump(&mut self, ctx: &mut Ctx<'_>) {
        if self.phase != MasterPhase::Ready {
            return;
        }
        let Some((max_inflight, max_subs)) = self.negotiated.as_ref().map(|negotiated| {
            (
                usize::from(negotiated.limits.max_inflight),
                usize::from(negotiated.limits.max_subscriptions),
            )
        }) else {
            return;
        };
        let sub_room = max_subs.saturating_sub(self.subs.active_count());
        let inflight_room = max_inflight.saturating_sub(self.corr.inflight());
        for (target, wanted) in self.subs.due(ctx.now, sub_room.min(inflight_room)) {
            self.subscribe(ctx, target, wanted);
        }
        self.pump_ahead(ctx, max_inflight);
        // A sent entry stops holding back its scope, so repeat until nothing is due.
        loop {
            let due = self.outbox.sendable(ctx.now);
            if due.is_empty() {
                return;
            }
            for intent in due {
                if self.corr.inflight() >= max_inflight {
                    return;
                }
                let body = match self.entry_body(ctx, intent) {
                    Some(Ok(body)) => body,
                    // Checked when queued, so a failure here is only defensive.
                    Some(Err(failure)) => {
                        let session = self
                            .outbox
                            .remove(intent)
                            .and_then(|entry| entry.mutation.session());
                        ctx.intent(intent, IntentStatus::Failed(failure));
                        self.outbox_changed(ctx, session);
                        continue;
                    }
                    None => continue,
                };
                let corr = self.send_request(
                    ctx,
                    Purpose::Outbox(intent),
                    SubId(0),
                    ctx.config.request_deadline,
                    body,
                );
                self.outbox.mark_sent(intent, corr);
            }
        }
    }

    fn subscribe(&mut self, ctx: &mut Ctx<'_>, target: Target, wanted: Wanted) {
        let body = match target {
            Target::SessionList => {
                self.catalog.subscription_started();
                ClientBody::SubscribeSessionList(SubscribeSessionList {
                    from: self.catalog.cursor().map(|seq| FeedCursor { seq }),
                    project_id: None,
                    include_archived: Archived::Yes,
                })
            }
            Target::Attention => {
                self.attention.subscription_started();
                ClientBody::SubscribeAttention(SubscribeAttention {
                    from: self.attention.cursor().map(|seq| AttentionCursor { seq }),
                })
            }
            Target::Queue(session) => self.queue_subscribe(session),
            Target::Session(session) => {
                let model = self
                    .sessions
                    .entry(session)
                    .or_insert_with(|| SessionModel::new(self.id, session));
                model.catching_up();
                let granted = |name: &str| {
                    self.negotiated.as_ref().is_some_and(|negotiated| {
                        negotiated
                            .capabilities
                            .iter()
                            .any(|capability| capability.is(name))
                    })
                };
                let deltas = match wanted.deltas {
                    DeltaPreference::OnWithToolArgs
                        if granted(Capability::DELTAS) && granted(Capability::TOOL_ARGS_DELTAS) =>
                    {
                        protocol::DeltaMode::OnWithToolArgs
                    }
                    DeltaPreference::On | DeltaPreference::OnWithToolArgs
                        if granted(Capability::DELTAS) =>
                    {
                        protocol::DeltaMode::On
                    }
                    DeltaPreference::Off
                    | DeltaPreference::On
                    | DeltaPreference::OnWithToolArgs => protocol::DeltaMode::Off,
                };
                ClientBody::SubscribeSession(SubscribeSession {
                    session_id: session,
                    from: model.cursor(),
                    deltas,
                    follow: match wanted.follow {
                        FollowMode::Live => protocol::Follow::Live,
                        FollowMode::ReplayOnly => protocol::Follow::ReplayOnly,
                    },
                })
            }
        };
        let sub = self.subs.activate(target);
        self.send_request(
            ctx,
            Purpose::Subscribe(sub),
            sub,
            ctx.config.request_deadline,
            body,
        );
    }
}
