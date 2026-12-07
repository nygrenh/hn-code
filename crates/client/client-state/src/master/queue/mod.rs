//! Followed queues: subscribe, feed pushes, and the overlaid view.
use crate::prelude::*;

use id_base::SessionId;
use protocol::{ClientBody, FrameHeader, QueueCursor, ServerBody, SubscribeQueue};

use super::frames::kind_name;
use super::{Ctx, MasterState};
use crate::queue::{QueueModel, queue_view};
use crate::subscriptions::{Target, Wanted};
use crate::view::{
    ClientEvent, DeltaPreference, FollowMode, IntentId, IntentReply, IntentStatus,
    ProtocolViolation, QueueView, SyncState,
};

impl MasterState {
    pub(super) fn open_queue(
        &mut self,
        ctx: &mut Ctx<'_>,
        id: IntentId,
        session: SessionId,
        include_terminal: u16,
    ) {
        let qualified = Q::new(self.id, session);
        self.queues
            .entry(session)
            .or_insert_with(|| QueueModel::new(qualified, include_terminal));
        self.subs.want(
            Target::Queue(session),
            Wanted::new(DeltaPreference::Off, FollowMode::Live),
        );
        ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
        self.pump(ctx);
    }

    pub(super) fn close_queue(&mut self, ctx: &mut Ctx<'_>, id: IntentId, session: SessionId) {
        self.subs.unwant(Target::Queue(session));
        self.send_unsubscribe(ctx, Target::Queue(session));
        self.queues.remove(&session);
        ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
    }

    /// The subscribe request of a followed queue, from its own cursor.
    pub(super) fn queue_subscribe(&mut self, session: SessionId) -> ClientBody {
        let qualified = Q::new(self.id, session);
        let model = self
            .queues
            .entry(session)
            .or_insert_with(|| QueueModel::new(qualified, 0));
        model.subscription_started();
        ClientBody::SubscribeQueue(SubscribeQueue {
            session_id: session,
            from: model.cursor().map(|change_seq| QueueCursor { change_seq }),
            include_terminal: model.include_terminal(),
        })
    }

    pub(super) fn queue_view(&self, session: SessionId) -> Option<QueueView> {
        let model = self.queues.get(&session)?;
        Some(queue_view(model, self.outbox.of_session(session)))
    }

    pub(super) fn queue_changed(&self, ctx: &mut Ctx<'_>, session: SessionId) {
        ctx.emit(ClientEvent::QueueChanged {
            session: Q::new(self.id, session),
        });
    }

    /// The queue's feed stopped; the projection stays as shown.
    pub(super) fn detach_queue(&mut self, ctx: &mut Ctx<'_>, session: SessionId) {
        if let Some(model) = self.queues.get_mut(&session) {
            model.set_sync(SyncState::Detached);
            self.queue_changed(ctx, session);
        }
    }

    pub(super) fn on_queue_push(
        &mut self,
        ctx: &mut Ctx<'_>,
        header: FrameHeader,
        session: SessionId,
        body: ServerBody,
    ) {
        let master = self.id;
        let Some(model) = self.queues.get_mut(&session) else {
            return;
        };
        let result = match body {
            ServerBody::QueueSnapshotPage(page) => model.apply_snapshot(master, page),
            ServerBody::QueueChanges(changes) => model.apply_changes(master, changes),
            ServerBody::Live(_) => {
                model.live();
                Ok(())
            }
            _ => {
                return self.violation(
                    ctx,
                    ProtocolViolation::UnexpectedFrame {
                        kind: kind_name(header.kind),
                    },
                );
            }
        };
        if result.is_err() {
            model.fetch_failed(crate::view::IntentFailure::MalformedResponse);
        }
        self.queue_changed(ctx, session);
        if result.is_err() {
            // The feed cannot resume past a row we refuse; resync on reconnect.
            self.violation(
                ctx,
                ProtocolViolation::MalformedBody {
                    kind: kind_name(header.kind),
                },
            );
            self.fail_connection(ctx, None);
        }
    }
}
