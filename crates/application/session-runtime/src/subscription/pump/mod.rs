//! The subscription pump: one page or one live item per step.
use crate::prelude::*;

use event_records::EventBody;
use session::re_exports::{BlockId, EncodedRecord, EventSeq};
use tokio::sync::{broadcast::error::RecvError, watch};

use crate::{
    ContextUsageView, DeltaTarget, EndReason, ResetReason, SpoolKey, Subscription,
    SubscriptionItem,
    actor::bounded_store,
    live::{LiveMsg, MAX_DELTA_BYTES, Progress, ProgressOf},
    publish::Notice,
};

use super::Phase;

/// Whether the durable log was already replayed for a live message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Replayed {
    No,
    Yes,
}

impl Subscription {
    /// Returns the next item, or `None` after a terminal `Reset` or `Ended`.
    ///
    /// Order: replay pages up to the registration head, `Live`, `Status`, `Usage` when known,
    /// the phase of a running turn or summary, a `BlockSnapshot` per open block, then live
    /// events, status and usage changes, deltas.
    /// A delta never precedes its block's `BlockStarted` on this subscription and never
    /// follows its end.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Session`] when a store read failed and [`ErrorKind::Timeout`] when it
    /// exceeded `store_op_deadline`. The subscription is then unusable; resubscribe.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe between items: dropping the future loses no durable data, since
    /// pages are read from the store by cursor. Waits for live data without a deadline.
    pub async fn next(&mut self) -> Result<Option<SubscriptionItem>, Error> {
        loop {
            if let Some(item) = self.pending.pop_front() {
                return Ok(Some(item));
            }
            match self.phase {
                Phase::Done => return Ok(None),
                Phase::Replay if self.delivered < self.head_seq => {
                    self.read_page().await?;
                }
                Phase::Replay => self.go_live(),
                Phase::Live if self.delivered < self.target => {
                    self.read_page().await?;
                }
                Phase::Live => self.wait_live().await?,
            }
        }
    }

    fn go_live(&mut self) {
        self.phase = Phase::Live;
        self.pending.push_back(SubscriptionItem::Live {
            next: self.delivered.saturating_add(1),
        });
        self.pending
            .push_back(SubscriptionItem::Status(self.status.current()));
        let usage = self.usage.as_mut();
        let usage = usage.and_then(|usage| usage.borrow_and_update().clone());
        self.pending
            .extend(usage.map(|usage| SubscriptionItem::Usage(Box::new(usage))));
        let snapshot = std::mem::take(&mut self.snapshot);
        self.pending.extend(snapshot.progress.map(progress_item));
        for block in snapshot.blocks {
            self.open.insert(block.block_id, block.upto_delta_seq);
            self.pending
                .push_back(SubscriptionItem::BlockSnapshot(block));
        }
        for chunk in snapshot.outputs {
            self.outputs.insert(chunk.tool_call_id);
            self.pending.push_back(SubscriptionItem::ToolOutput(chunk));
        }
    }

    async fn wait_live(&mut self) -> Result<(), Error> {
        if let Some(message) = self.held.take() {
            self.on_live(Ok(message), Replayed::Yes);
            return Ok(());
        }
        if let Some(message) = self.lookahead.take() {
            self.on_live(Ok(message), Replayed::No);
            return Ok(());
        }
        let deltas = self.live.is_some();
        tokio::select! {
            biased;
            notice = self.notices.recv() => {
                self.on_notice(notice);
                Ok(())
            }
            status = self.status.changed() => {
                // A closed watch means the actor is gone; the notices say how.
                if let Ok(status) = status {
                    self.pending.push_back(SubscriptionItem::Status(status));
                }
                Ok(())
            }
            usage = next_usage(self.usage.as_mut()) => {
                match usage {
                    Some(usage) => self
                        .pending
                        .extend(usage.map(|usage| SubscriptionItem::Usage(Box::new(usage)))),
                    None => self.usage = None,
                }
                Ok(())
            }
            message = recv_live(self.live.as_mut().map(|(_, receiver)| receiver)), if deltas => {
                self.on_live(message, Replayed::No);
                Ok(())
            }
        }
    }

    fn on_notice(&mut self, notice: Result<Notice, RecvError>) {
        match notice {
            Ok(Notice::Committed { head }) => self.target = self.target.max(head.get()),
            Ok(Notice::Closed) => self.end(SubscriptionItem::Ended {
                reason: EndReason::Shutdown,
            }),
            Err(RecvError::Lagged(_)) => self.reset(ResetReason::Lagged),
            Err(RecvError::Closed) => self.reset(ResetReason::SourceRestarted),
        }
    }

    /// Queues one live message, or holds it until the replay reaches its durable start.
    fn on_live(&mut self, message: Result<LiveMsg, RecvError>, replayed: Replayed) {
        let started = match &message {
            Ok(LiveMsg::Delta { block, .. }) => self.open.contains_key(block),
            Ok(LiveMsg::Output(chunk)) => self.outputs.contains(&chunk.tool_call_id),
            _ => true,
        };
        if !started {
            // Its start committed before it, so the head now is a finite replay target.
            let head = self.status.current().head_seq.get();
            if replayed == Replayed::No && head > self.delivered {
                self.target = self.target.max(head);
                self.held = message.ok();
            }
            return;
        }
        match message {
            Ok(LiveMsg::Delta { block, seq, text }) => self.on_delta(block, seq, text),
            Ok(LiveMsg::Progress(progress)) => {
                self.pending.push_back(progress_item(progress));
            }
            Ok(LiveMsg::ToolArgs {
                tool_call,
                seq,
                json,
            }) => {
                self.pending.push_back(SubscriptionItem::ToolArgs {
                    tool_call_id: tool_call,
                    delta_seq: seq,
                    json_text: json,
                });
            }
            Ok(LiveMsg::Output(chunk)) => {
                self.pending.push_back(SubscriptionItem::ToolOutput(chunk));
            }
            Err(RecvError::Lagged(_)) => {
                self.gap();
            }
            // The live buffers outlive every subscription; nothing more will arrive.
            Err(RecvError::Closed) => {
                self.live = None;
            }
        }
    }

    fn on_delta(&mut self, block: BlockId, seq: u32, text: String) {
        if self.open.get(&block).is_none_or(|upto| seq <= *upto) {
            return;
        }
        let mut last = seq;
        let mut text = text;
        while self.lookahead.is_none()
            && let Some((_, receiver)) = self.live.as_mut()
        {
            match receiver.try_recv() {
                Ok(LiveMsg::Delta {
                    block: next_block,
                    seq: next_seq,
                    text: next_text,
                }) if next_block == block
                    && next_seq == last.saturating_add(1)
                    && text.len() + next_text.len() <= MAX_DELTA_BYTES =>
                {
                    text.push_str(&next_text);
                    last = next_seq;
                }
                Ok(other) => {
                    self.lookahead = Some(other);
                    break;
                }
                Err(_) => break,
            }
        }
        self.open.insert(block, last);
        self.pending.push_back(SubscriptionItem::BlockDelta {
            block_id: block,
            delta_seq: last,
            text,
        });
    }

    /// Deltas were lost: the current phase, a gap per open block, then fresh snapshots.
    fn gap(&mut self) {
        let Some((live, _)) = self.live.as_ref() else {
            return;
        };
        let snapshots = live.snapshots_of(self.open.keys().copied());
        let outputs = live.outputs_of(self.outputs.iter().copied());
        self.pending
            .extend(live.current_progress().map(progress_item));
        for block in self.open.keys() {
            self.pending.push_back(SubscriptionItem::DeltaGap {
                target: DeltaTarget::Block(*block),
            });
        }
        for call in &self.outputs {
            self.pending.push_back(SubscriptionItem::DeltaGap {
                target: DeltaTarget::ToolOutput(*call),
            });
        }
        for snapshot in snapshots {
            self.open.insert(snapshot.block_id, snapshot.upto_delta_seq);
            self.pending
                .push_back(SubscriptionItem::BlockSnapshot(snapshot));
        }
        for chunk in outputs {
            self.pending.push_back(SubscriptionItem::ToolOutput(chunk));
        }
    }

    fn reset(&mut self, reason: ResetReason) {
        let resume_from = self.delivered;
        self.end(SubscriptionItem::Reset {
            reason,
            resume_from,
        });
    }

    fn end(&mut self, item: SubscriptionItem) {
        self.pending.clear();
        self.pending.push_back(item);
        self.phase = Phase::Done;
        self.live = None;
    }

    /// Queues one bounded page after `delivered`.
    async fn read_page(&mut self) -> Result<(), Error> {
        let from = EventSeq::new(self.delivered.saturating_add(1))
            .map_err(|source| session_runtime_err!(Internal, "invalid replay cursor", source))?;
        let page = bounded_store(
            self.store_deadline,
            self.db.read_events(from, self.page_bytes),
            "event replay failed",
        )
        .await?;
        let Some(last) = page.records.last() else {
            // Nothing past `delivered` is committed: stop asking for more.
            self.target = self.delivered;
            self.head_seq = self.head_seq.min(self.delivered);
            return Ok(());
        };
        self.delivered = last.record().seq().get();
        self.target = self.target.max(self.delivered);
        for record in &page.records {
            self.track(record);
        }
        self.pending
            .push_back(SubscriptionItem::Events(page.records));
        Ok(())
    }

    /// Follows block lifecycles, so deltas are ordered after their start.
    fn track(&mut self, record: &EncodedRecord) {
        match record.record().decode_body() {
            Ok(EventBody::BlockStarted(body)) => {
                self.open.entry(body.block_id).or_insert(0);
            }
            Ok(EventBody::BlockCompleted(body)) => {
                self.open.remove(&body.block_id);
            }
            Ok(EventBody::BlockAborted(body)) => {
                self.open.remove(&body.block_id);
            }
            Ok(EventBody::ToolCallStarted(body)) => {
                self.outputs.insert(body.tool_call_id);
            }
            Ok(EventBody::ToolCallCompleted(body)) => {
                self.outputs.remove(&body.tool_call_id);
            }
            Ok(EventBody::WorkspaceActionStarted(body)) => {
                self.outputs
                    .insert(SpoolKey::from(body.item_id).as_tool_call());
            }
            Ok(EventBody::WorkspaceActionFinished(body)) => {
                self.outputs
                    .remove(&SpoolKey::from(body.item_id).as_tool_call());
            }
            _ => {}
        }
    }
}

fn progress_item(progress: Progress) -> SubscriptionItem {
    let phase = progress.phase;
    match progress.of {
        ProgressOf::Turn(turn_id, round) => SubscriptionItem::Progress {
            turn_id,
            round,
            phase,
        },
        ProgressOf::Summary(summary_id) => SubscriptionItem::SummaryProgress { summary_id, phase },
    }
}

/// Resolves with the newest value, or with `None` once no more can come.
async fn next_usage(
    receiver: Option<&mut watch::Receiver<Option<ContextUsageView>>>,
) -> Option<Option<ContextUsageView>> {
    let Some(receiver) = receiver else {
        return std::future::pending().await;
    };
    receiver.changed().await.ok()?;
    Some(receiver.borrow_and_update().clone())
}

async fn recv_live(
    receiver: Option<&mut tokio::sync::broadcast::Receiver<LiveMsg>>,
) -> Result<LiveMsg, RecvError> {
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}
