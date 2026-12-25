//! The `SubscribeSession` pump: replay, `Live`, status, deltas, live events (S3-2 §5.2).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use observe_base::tracing::debug;
use protocol::{
    ContextUsagePush, Corr, DeltaGap, EndReason, Follow, GapTarget, Kind, MAX_BODY, ResetReason,
    ServerBody, SessionEvents, SessionStatusPush, SubHead, SubId, SubscribeSession,
    SummaryProgress, ToolArgsDelta, ToolOutputDelta, TurnPhase, TurnProgress, WireBytes, WireCodec,
    WireEvent,
};
use session_runtime::{DeltaTarget, SubscriptionItem, re_exports::EncodedRecord};

use super::{blocks::Blocks, durable, end, live, opened, release, reset, runtime_refused};
use crate::{
    conn::{
        Conn,
        outbound::{Pushed, StateKey, SubKey},
    },
    wire::{events::wire_event, outbound},
};

/// Room for the header and the vector length of a `SessionEvents` frame.
const EVENTS_OVERHEAD: usize = 64;

/// Registers a session sub, answers `Subscribed`, then pumps until the sub ends.
pub(crate) async fn session(conn: Arc<Conn>, corr: Corr, sub: SubId, body: SubscribeSession) {
    let runtime = &conn.shared.runtime;
    let (session_id, request) = crate::wire::inbound::subscribe_session(&body);
    let deadline = conn.shared.config.parts().request_deadline;
    let started = tokio::time::timeout(deadline, async {
        let entry = runtime.get_session(session_id).await?;
        let subscription = runtime.subscribe(session_id, request).await?;
        Ok::<_, master_runtime::Error>((entry, subscription))
    })
    .await;
    let (entry, mut subscription) = match started {
        Ok(Ok(started)) => started,
        Ok(Err(error)) => {
            return runtime_refused(&conn, corr, sub, &error, Kind::SUBSCRIBE_SESSION);
        }
        Err(_elapsed) => {
            return super::refused(
                &conn,
                corr,
                sub,
                crate::wire::errors::local(
                    &protocol::ErrorDetail::Timeout {
                        op: protocol::TimeoutOp::REQUEST,
                    },
                    "request timed out",
                    None,
                ),
            );
        }
    };
    let flags = outbound::session_flags(&entry);
    let head = SubHead::Session {
        head_seq: subscription.head_seq(),
        head_hash: None,
        status: outbound::live_status(subscription.status().status),
    };
    let Some(key) = opened(&conn, corr, sub, body.from.after_seq, head) else {
        return;
    };
    let mut pump = Pump {
        conn: Arc::clone(&conn),
        key,
        flags,
        blocks: Blocks::default(),
        replay: true,
        gapped: Vec::new(),
        tool_args: body.deltas == protocol::DeltaMode::OnWithToolArgs,
    };
    let mut low = conn.out.low_watch();
    loop {
        if pump.replay || subscription.is_behind() {
            conn.out.room(key).await;
        }
        let gaps = pump.blocks.has_gaps();
        let item = tokio::select! {
            item = subscription.next() => item,
            changed = low.changed(), if gaps => {
                if changed.is_err() {
                    break;
                }
                if !pump.snapshots() {
                    break;
                }
                continue;
            }
        };
        let item = match item {
            Ok(Some(item)) => item,
            Ok(None) => {
                end(&conn, key, EndReason::SHUTDOWN);
                break;
            }
            Err(error) => {
                debug!(error = %error, "session subscription failed");
                reset(
                    &conn,
                    key,
                    ResetReason::SOURCE_RESTARTED,
                    conn.out.sent_through(key).saturating_add(1),
                );
                break;
            }
        };
        let continued = match item {
            SubscriptionItem::Live { next } => {
                pump.replay = false;
                if !live(&conn, key, next) {
                    break;
                }
                if body.follow == Follow::ReplayOnly {
                    end(&conn, key, EndReason::REPLAY_COMPLETE);
                    break;
                }
                true
            }
            item => pump.item(item),
        };
        if !continued {
            break;
        }
        if conn.out.is_low() && pump.blocks.has_gaps() && !pump.snapshots() {
            break;
        }
    }
    release(&conn, key);
}

struct Pump {
    conn: Arc<Conn>,
    key: SubKey,
    flags: protocol::SessionFlags,
    blocks: Blocks,
    replay: bool,
    /// Tool delta streams announced as gapped.
    gapped: Vec<GapTarget>,
    /// Whether argument deltas were asked for.
    tool_args: bool,
}

impl Pump {
    /// Handles one item; `false` once the sub is over.
    fn item(&mut self, item: SubscriptionItem) -> bool {
        let conn = &self.conn;
        let key = self.key;
        match item {
            SubscriptionItem::Events(records) => self.events(&records),
            SubscriptionItem::Live { .. } => true,
            SubscriptionItem::Status(view) => {
                let push = SessionStatusPush {
                    status: outbound::live_status(view.status),
                    pending_approvals: view.pending_approval_count,
                    oldest_approval: view.pending_approval,
                    waiting_plan: view.waiting_plan,
                    open_choice: view.pending_choice,
                    flags: self.flags,
                    head_seq: view.head_seq.get(),
                };
                self.state(StateKey::Status, ServerBody::SessionStatusPush(push))
            }
            SubscriptionItem::Usage(view) => self.state(
                StateKey::Usage,
                ServerBody::ContextUsagePush(ContextUsagePush {
                    usage: outbound::context_usage(&view),
                }),
            ),
            SubscriptionItem::BlockSnapshot(snapshot) => {
                self.blocks.snapshot(&snapshot);
                let body = super::blocks::wire_snapshot(conn.wire, &snapshot);
                self.exempt(ServerBody::BlockSnapshot(body))
            }
            SubscriptionItem::BlockDelta {
                block_id,
                delta_seq,
                text,
            } => {
                if !self.blocks.delta(block_id, delta_seq, &text) {
                    return true;
                }
                match conn.out.push_delta(key, block_id, delta_seq, text) {
                    Pushed::Queued | Pushed::Overflow => true,
                    Pushed::Closed => false,
                    Pushed::Dropped => {
                        if self.blocks.drop_delta(block_id) {
                            return self.exempt(ServerBody::DeltaGap(DeltaGap {
                                target: GapTarget::Block(block_id),
                            }));
                        }
                        true
                    }
                }
            }
            SubscriptionItem::Progress {
                turn_id,
                round,
                phase,
            } => {
                let (phase, ahead) = wire_phase(phase);
                let progress = TurnProgress {
                    turn_id,
                    phase,
                    round: u16::try_from(round).unwrap_or(u16::MAX),
                    ahead,
                };
                self.state(
                    StateKey::Progress(turn_id),
                    ServerBody::TurnProgress(progress),
                )
            }
            SubscriptionItem::SummaryProgress { summary_id, phase } => {
                let (phase, ahead) = wire_phase(phase);
                let progress = SummaryProgress {
                    summary_id,
                    phase,
                    ahead,
                };
                self.state(
                    StateKey::SummaryProgress(summary_id),
                    ServerBody::SummaryProgress(progress),
                )
            }
            SubscriptionItem::DeltaGap {
                target: DeltaTarget::Block(block_id),
            } => {
                self.blocks.runtime_gap(block_id);
                self.exempt(ServerBody::DeltaGap(DeltaGap {
                    target: GapTarget::Block(block_id),
                }))
            }
            SubscriptionItem::DeltaGap {
                target: DeltaTarget::ToolOutput(call),
            } => {
                mark_gap(&mut self.gapped, GapTarget::ToolOutput(call));
                self.exempt(ServerBody::DeltaGap(DeltaGap {
                    target: GapTarget::ToolOutput(call),
                }))
            }
            SubscriptionItem::ToolArgs {
                tool_call_id,
                delta_seq,
                json_text,
            } if self.tool_args => self.lossy(
                GapTarget::ToolArgs(tool_call_id),
                ServerBody::ToolArgsDelta(ToolArgsDelta {
                    tool_call_id,
                    delta_seq,
                    json_text,
                }),
            ),
            SubscriptionItem::ToolArgs { .. } => true,
            SubscriptionItem::ToolOutput(chunk) => self.lossy(
                GapTarget::ToolOutput(chunk.tool_call_id),
                ServerBody::ToolOutputDelta(ToolOutputDelta {
                    tool_call_id: chunk.tool_call_id,
                    stream: match chunk.stream {
                        session_runtime::re_exports::OutputStream::Stdout => {
                            protocol::OutputStream::STDOUT
                        }
                        session_runtime::re_exports::OutputStream::Stderr => {
                            protocol::OutputStream::STDERR
                        }
                    },
                    offset: chunk.offset,
                    data: WireBytes::new(chunk.data),
                }),
            ),
            SubscriptionItem::Reset {
                reason,
                resume_from,
            } => {
                let reason = match reason {
                    session_runtime::ResetReason::Lagged => ResetReason::LAGGED,
                    session_runtime::ResetReason::SourceRestarted => ResetReason::SOURCE_RESTARTED,
                };
                reset(conn, key, reason, resume_from);
                false
            }
            SubscriptionItem::Ended { .. } => {
                end(conn, key, EndReason::SHUTDOWN);
                false
            }
        }
    }

    /// Packs records into `SessionEvents` frames of at least one event each.
    fn events(&mut self, records: &[EncodedRecord]) -> bool {
        let budget = MAX_BODY.saturating_sub(EVENTS_OVERHEAD);
        let mut batch: Vec<WireEvent> = Vec::new();
        let mut size = 0_usize;
        for record in records {
            self.blocks.observe(record);
            let event = wire_event(record);
            let cost = estimate(self.conn.wire, &event);
            if !batch.is_empty() && size.saturating_add(cost) > budget {
                if !self.flush(std::mem::take(&mut batch)) {
                    return false;
                }
                size = 0;
            }
            size = size.saturating_add(cost);
            batch.push(event);
        }
        batch.is_empty() || self.flush(batch)
    }

    fn flush(&self, batch: Vec<WireEvent>) -> bool {
        let through = batch.last().map(|event| event.seq);
        durable(
            &self.conn,
            self.key,
            ServerBody::SessionEvents(SessionEvents { events: batch }),
            through,
        )
    }

    fn state(&self, state_key: StateKey, body: ServerBody) -> bool {
        match self.conn.frame(Corr(0), self.key.sub, body) {
            Ok(frame) => self.conn.out.push_state(self.key, state_key, frame) != Pushed::Closed,
            Err(error) => {
                debug!(error = %error, "state push not encoded");
                true
            }
        }
    }

    /// Queues a lossy tool delta; a drop announces one `DeltaGap` until a delta of the
    /// same target is queued again.
    fn lossy(&mut self, target: GapTarget, body: ServerBody) -> bool {
        let frame = match self.conn.frame(Corr(0), self.key.sub, body) {
            Ok(frame) => frame,
            Err(error) => {
                debug!(error = %error, "delta not encoded");
                return true;
            }
        };
        match self.conn.out.push_lossy(self.key, frame) {
            Pushed::Queued | Pushed::Overflow => {
                self.gapped.retain(|gapped| *gapped != target);
                true
            }
            Pushed::Closed => false,
            Pushed::Dropped => {
                if mark_gap(&mut self.gapped, target) {
                    return self.exempt(ServerBody::DeltaGap(DeltaGap { target }));
                }
                true
            }
        }
    }

    fn exempt(&self, body: ServerBody) -> bool {
        match self.conn.frame(Corr(0), self.key.sub, body) {
            Ok(frame) => self.conn.out.push_exempt(self.key, frame) != Pushed::Closed,
            Err(error) => {
                debug!(error = %error, "push not encoded");
                true
            }
        }
    }

    /// Resends the tails of blocks whose deltas the endpoint dropped.
    fn snapshots(&mut self) -> bool {
        if !self.conn.out.is_low() {
            return true;
        }
        let snapshots = self.blocks.take_snapshots(self.conn.wire);
        snapshots
            .into_iter()
            .all(|snapshot| self.exempt(ServerBody::BlockSnapshot(snapshot)))
    }
}

/// Most tool delta streams remembered as gapped; the oldest is forgotten first.
const MAX_GAPPED: usize = 64;

/// Records `target` as gapped; `false` when it already was.
fn mark_gap(gapped: &mut Vec<GapTarget>, target: GapTarget) -> bool {
    if gapped.contains(&target) {
        return false;
    }
    if gapped.len() >= MAX_GAPPED {
        gapped.remove(0);
    }
    gapped.push(target);
    true
}

/// The encoded size of one event; JSON carries the record in base64url.
fn estimate(codec: WireCodec, event: &WireEvent) -> usize {
    let record = event.record.len();
    match codec {
        WireCodec::Postcard => record.saturating_add(48),
        WireCodec::Json => record.saturating_mul(4).div_ceil(3).saturating_add(200),
    }
}

/// The wire phase, and the requests before a queued one.
const fn wire_phase(phase: session_runtime::re_exports::TurnPhase) -> (TurnPhase, Option<u32>) {
    use session_runtime::re_exports::TurnPhase as Runtime;
    let phase = match phase {
        Runtime::QueuedForModel { ahead } => return (TurnPhase::QUEUED_FOR_MODEL, Some(ahead)),
        Runtime::WaitingForModel => TurnPhase::WAITING_FOR_MODEL,
        Runtime::Streaming => TurnPhase::STREAMING,
        Runtime::RunningTool => TurnPhase::RUNNING_TOOL,
        Runtime::AwaitingApproval => TurnPhase::AWAITING_APPROVAL,
        Runtime::WaitingForWorkspace => TurnPhase::WAITING_FOR_WORKSPACE,
        Runtime::WaitingForResource => TurnPhase::WAITING_FOR_RESOURCE,
    };
    (phase, None)
}
