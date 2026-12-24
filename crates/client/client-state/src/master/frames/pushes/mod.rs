//! Pushes, routed by subscription id.
use crate::prelude::*;

use id_base::SessionId;
use protocol::{
    DeltaGap, EndReason, FrameHeader, GapTarget, ResetReason, ServerBody, SubId, SubscriptionReset,
};

use super::kind_name;
use crate::master::{Ctx, MasterState};
use crate::session::{UnknownBlock, UnknownCall};
use crate::subscriptions::{SubLookup, Target};
use crate::view::{
    AttentionChange, ClientEvent, IntegrityFailure, IntegrityFault, ProtocolViolation,
    SessionChange, SyncState,
};

impl MasterState {
    pub(super) fn on_push(&mut self, ctx: &mut Ctx<'_>, header: FrameHeader, body: ServerBody) {
        let target = match self.subs.lookup(header.sub) {
            SubLookup::Active(target) => target,
            SubLookup::Stale => return,
            SubLookup::Unknown => {
                return self.violation(
                    ctx,
                    ProtocolViolation::UnknownSubscription {
                        sub: header.sub.0,
                        kind: kind_name(header.kind),
                    },
                );
            }
        };
        match body {
            ServerBody::SubscriptionReset(reset) => self.on_reset(ctx, header.sub, target, reset),
            ServerBody::SubscriptionEnded(ended) => {
                self.on_ended(ctx, header.sub, target, ended.reason);
            }
            body => match target {
                Target::SessionList => self.on_catalog_push(ctx, header, body),
                Target::Attention => self.on_attention_push(ctx, header, body),
                Target::Session(session) => self.on_session_push(ctx, header, session, body),
                Target::Queue(session) => self.on_queue_push(ctx, header, session, body),
            },
        }
    }

    pub(super) fn on_attention_push(
        &mut self,
        ctx: &mut Ctx<'_>,
        header: FrameHeader,
        body: ServerBody,
    ) {
        let mut applied = Vec::new();
        let mut notifications = Vec::new();
        let result = match body {
            ServerBody::AttentionSnapshotPage(page) => {
                match self.attention.apply_snapshot(self.id, page) {
                    Ok(Some(fired)) => {
                        ctx.emit(ClientEvent::Attention {
                            master: self.id,
                            change: AttentionChange::Replaced,
                        });
                        notifications = fired;
                        let sessions: Vec<_> = self.sessions.keys().copied().collect();
                        for session in sessions {
                            self.ahead_attention(ctx, session);
                        }
                        Ok(())
                    }
                    Ok(None) => Ok(()),
                    Err(error) => Err(error),
                }
            }
            ServerBody::AttentionChanges(changes) => {
                self.attention
                    .apply_changes(self.id, changes, &mut applied, &mut notifications)
            }
            ServerBody::Live(_) => {
                self.attention.live();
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
        for entry in applied {
            let session = *entry.session.id();
            if let Some(resolved) = entry.resolved {
                self.approval_answered(ctx, session, resolved.approval);
            }
            self.ahead_attention(ctx, session);
            ctx.emit(ClientEvent::Attention {
                master: self.id,
                change: AttentionChange::Entry(Box::new(entry)),
            });
        }
        for notification in notifications {
            ctx.emit(ClientEvent::Notify(notification));
        }
        if result.is_err() {
            // The feed cannot resume past an entry we refuse; resync on reconnect.
            self.violation(
                ctx,
                ProtocolViolation::MalformedBody {
                    kind: kind_name(header.kind),
                },
            );
            self.fail_connection(ctx, None);
        }
    }

    /// The sub is dead; the next pump resubscribes from the client's own cursor,
    /// never from the advisory `resume_from` (S3-2 §5.5).
    pub(super) fn on_reset(
        &mut self,
        ctx: &mut Ctx<'_>,
        sub: SubId,
        target: Target,
        reset: SubscriptionReset,
    ) {
        self.subs.drop_sub(sub);
        match target {
            Target::Session(session) => self.detach_session(ctx, session),
            Target::Queue(session) => self.detach_queue(ctx, session),
            Target::SessionList | Target::Attention => {}
        }
        if reset.reason == ResetReason::RESYNC_REQUIRED {
            match target {
                Target::SessionList => self.catalog.reset(),
                Target::Attention => self.attention.reset(),
                Target::Queue(session) => {
                    if let Some(model) = self.queues.get_mut(&session) {
                        model.reset();
                    }
                }
                Target::Session(_) => {}
            }
        }
    }

    pub(super) fn on_ended(
        &mut self,
        ctx: &mut Ctx<'_>,
        sub: SubId,
        target: Target,
        reason: EndReason,
    ) {
        self.subs.drop_sub(sub);
        let session = match target {
            Target::Session(session) => {
                self.detach_session(ctx, session);
                Some(session)
            }
            Target::Queue(session) => {
                self.detach_queue(ctx, session);
                None
            }
            Target::SessionList | Target::Attention => None,
        };
        if reason == EndReason::REPLAY_COMPLETE {
            self.subs.unwant(target);
            match target {
                Target::SessionList => {
                    self.catalog.confirmed();
                    ctx.emit(ClientEvent::SessionListChanged { master: self.id });
                }
                Target::Queue(session) => {
                    if let Some(model) = self.queues.get_mut(&session) {
                        model.finish_replay();
                    }
                }
                Target::Session(_) | Target::Attention => {}
            }
        } else if reason == EndReason::SHUTDOWN {
            self.fail_feed(target, crate::view::IntentFailure::ConnectionLost);
            self.subs.suspend(target);
        } else {
            self.fail_feed(target, crate::view::IntentFailure::MasterUnavailable);
            self.subs.unwant(target);
            if let Some(session) = session {
                ctx.emit(ClientEvent::SessionGone {
                    session: Q::new(self.id, session),
                });
            }
        }
    }

    pub(super) fn on_catalog_push(
        &mut self,
        ctx: &mut Ctx<'_>,
        header: FrameHeader,
        body: ServerBody,
    ) {
        let encode = ctx.config.cache == crate::config::CacheMode::On;
        let result = match body {
            ServerBody::SessionListSnapshotPage(page) => {
                match self.catalog.apply_snapshot(self.id, page, encode) {
                    Ok(delta) => {
                        if let Some(delta) = delta {
                            self.cache_catalog(ctx, delta);
                        }
                        Ok(())
                    }
                    Err(error) => Err(error),
                }
            }
            ServerBody::SessionListChanges(changes) => {
                let mut delta = crate::catalog::CatalogDelta::default();
                let result = self
                    .catalog
                    .apply_changes(self.id, changes, encode, &mut delta);
                self.cache_catalog(ctx, delta);
                result
            }
            ServerBody::Live(_) => {
                self.catalog.confirmed();
                return ctx.emit(ClientEvent::SessionListChanged { master: self.id });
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
        match result {
            Ok(()) => ctx.emit(ClientEvent::SessionListChanged { master: self.id }),
            Err(_) => {
                self.catalog
                    .fetch_failed(crate::view::IntentFailure::MalformedResponse);
                // The feed cannot be resumed past a row we refuse; resync on reconnect.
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

    pub(super) fn on_session_push(
        &mut self,
        ctx: &mut Ctx<'_>,
        header: FrameHeader,
        session: SessionId,
        body: ServerBody,
    ) {
        let qualified = Q::new(self.id, session);
        let Some(model) = self.sessions.get_mut(&session) else {
            return;
        };
        let mut changes = Vec::new();
        let mut failure = None;
        let mut unknown_block = None;
        let mut unknown_call = None;
        let mut verified = Vec::new();
        let was_upgrade = matches!(
            model.view().projection,
            crate::view::ProjectionState::UpgradeRequired { .. }
        );
        match body {
            ServerBody::SessionEvents(events) => {
                let before = model.view().head_seq;
                let mut records = super::super::store::cached_records(&events.events);
                failure = model.apply_events(events.events, &mut changes).err();
                let accepted = model.view().head_seq.saturating_sub(before);
                records.truncate(usize::try_from(accepted).unwrap_or(usize::MAX));
                verified = records;
            }
            ServerBody::Live(live) => {
                let head = model.view().head_seq;
                if live.next == head.saturating_add(1) {
                    model.set_sync(SyncState::Live);
                    changes.push(SessionChange::CaughtUp);
                } else {
                    let found = IntegrityFailure {
                        seq: live.next,
                        fault: IntegrityFault::LiveMismatch,
                    };
                    model.fail_integrity(found);
                    failure = Some(found);
                }
            }
            ServerBody::SessionStatusPush(push) => {
                changes.push(SessionChange::Status(model.apply_status_push(&push)));
            }
            ServerBody::ContextUsagePush(push) => {
                model.apply_usage(push.usage);
                changes.push(SessionChange::ContextUsage);
            }
            ServerBody::BlockSnapshot(snapshot) => match model.apply_snapshot(snapshot) {
                Ok(change) => changes.extend(change),
                Err(UnknownBlock(block)) => unknown_block = Some(block),
            },
            ServerBody::BlockDelta(delta) => match model.apply_delta(delta) {
                Ok(change) => changes.extend(change),
                Err(UnknownBlock(block)) => unknown_block = Some(block),
            },
            ServerBody::DeltaGap(DeltaGap {
                target: GapTarget::Block(block),
            }) => match model.apply_gap(block) {
                Ok(change) => changes.extend(change),
                Err(UnknownBlock(block)) => unknown_block = Some(block),
            },
            ServerBody::TurnProgress(progress) => {
                changes.extend(model.apply_progress(&progress, ctx.clock.now().ok()));
            }
            ServerBody::SummaryProgress(progress) => {
                changes.extend(model.apply_summary_progress(&progress));
            }
            ServerBody::ToolOutputDelta(delta) => match model.apply_tool_output(&delta) {
                Ok(change) => changes.extend(change),
                Err(UnknownCall(call)) => unknown_call = (!model.is_ahead(call)).then_some(call),
            },
            ServerBody::DeltaGap(DeltaGap {
                target: GapTarget::ToolOutput(call),
            }) => match model.apply_output_gap(call) {
                Ok(change) => changes.extend(change),
                Err(UnknownCall(call)) => unknown_call = (!model.is_ahead(call)).then_some(call),
            },
            ServerBody::ToolArgsDelta(delta) => changes.extend(model.apply_tool_args(delta)),
            ServerBody::DeltaGap(DeltaGap {
                target: GapTarget::ToolArgs(call),
            }) => changes.extend(model.apply_args_gap(call)),
            _ => {
                return self.violation(
                    ctx,
                    ProtocolViolation::UnexpectedFrame {
                        kind: kind_name(header.kind),
                    },
                );
            }
        }
        let upgrade = match model.view().projection {
            crate::view::ProjectionState::UpgradeRequired { seq, kind } if !was_upgrade => {
                Some((seq, kind))
            }
            crate::view::ProjectionState::Current
            | crate::view::ProjectionState::IntegrityFailed(_)
            | crate::view::ProjectionState::UpgradeRequired { .. } => None,
        };
        for change in changes {
            ctx.emit(ClientEvent::Session {
                session: qualified,
                change,
            });
        }
        self.cache_records(ctx, session, verified);
        if let Some((seq, kind)) = upgrade {
            ctx.emit(ClientEvent::UpgradeRequired {
                session: qualified,
                seq,
                kind,
            });
        }
        if let Some(block) = unknown_block {
            self.violation(ctx, ProtocolViolation::UnknownBlock { block });
        }
        if let Some(call) = unknown_call {
            self.violation(ctx, ProtocolViolation::UnknownToolCall { call });
        }
        if let Some(failure) = failure {
            ctx.emit(ClientEvent::IntegrityFailed {
                session: qualified,
                failure,
            });
            // No retry: a master serving a bad chain won't fix itself on a resubscribe.
            self.subs.unwant(Target::Session(session));
            self.send_unsubscribe(ctx, Target::Session(session));
            if let Some(model) = self.sessions.get_mut(&session) {
                model.set_sync(SyncState::Detached);
            }
            self.drop_cached_session(ctx, session);
        }
    }
}
