//! The subscription pump: one page or one live item per step.
use crate::prelude::*;

use event_records::EventBody;
use session::re_exports::{BlockId, EncodedRecord, EventSeq};
use tokio::{sync::broadcast::error::RecvError, time::timeout};

use crate::{
    EndReason, ResetReason, Subscription, SubscriptionItem,
    live::{LiveMsg, MAX_DELTA_BYTES},
    publish::Notice,
};

use super::Phase;

impl Subscription {
    /// Returns the next item, or `None` after a terminal `Reset` or `Ended`.
    ///
    /// Order: replay pages up to the registration head, `Live`, `Status`, a
    /// `BlockSnapshot` per open block, then live events, status changes and deltas.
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
        for snapshot in std::mem::take(&mut self.snapshots) {
            self.open.insert(snapshot.block_id, snapshot.upto_delta_seq);
            self.pending
                .push_back(SubscriptionItem::BlockSnapshot(snapshot));
        }
    }

    async fn wait_live(&mut self) -> Result<(), Error> {
        if let Some(message) = self.lookahead.take() {
            return self.on_live(Ok(message)).await;
        }
        let deltas = self.live.is_some();
        tokio::select! {
            biased;
            notice = self.notices.recv() => self.on_notice(notice),
            status = self.status.changed() => {
                // A closed watch means the actor is gone; the notices say how.
                if let Ok(status) = status {
                    self.pending.push_back(SubscriptionItem::Status(status));
                }
                Ok(())
            }
            message = recv_live(self.live.as_mut().map(|(_, receiver)| receiver)), if deltas => {
                self.on_live(message).await
            }
        }
    }

    fn on_notice(&mut self, notice: Result<Notice, RecvError>) -> Result<(), Error> {
        match notice {
            Ok(Notice::Committed { head }) => self.target = self.target.max(head.get()),
            Ok(Notice::Closed) => self.end(SubscriptionItem::Ended {
                reason: EndReason::Shutdown,
            }),
            Err(RecvError::Lagged(_)) => self.reset(ResetReason::Lagged),
            Err(RecvError::Closed) => self.reset(ResetReason::SourceRestarted),
        }
        Ok(())
    }

    async fn on_live(&mut self, message: Result<LiveMsg, RecvError>) -> Result<(), Error> {
        match message {
            Ok(LiveMsg::Delta { block, seq, text }) => self.on_delta(block, seq, text).await,
            Ok(LiveMsg::Progress { turn, round, phase }) => {
                self.pending.push_back(SubscriptionItem::Progress {
                    turn_id: turn,
                    round,
                    phase,
                });
                Ok(())
            }
            Err(RecvError::Lagged(_)) => {
                self.gap();
                Ok(())
            }
            // The live buffers outlive every subscription; nothing more will arrive.
            Err(RecvError::Closed) => {
                self.live = None;
                Ok(())
            }
        }
    }

    async fn on_delta(&mut self, block: BlockId, seq: u32, text: String) -> Result<(), Error> {
        if !self.open.contains_key(&block) {
            // Its BlockStarted committed before the delta: read up to the store head.
            self.catch_up().await?;
        }
        let Some(&upto) = self.open.get(&block) else {
            return Ok(());
        };
        if seq <= upto {
            return Ok(());
        }
        let mut last = seq;
        let mut text = text;
        while let Some((_, receiver)) = self.live.as_mut() {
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
        Ok(())
    }

    /// Deltas were lost: a gap per open block, then fresh snapshots.
    fn gap(&mut self) {
        let Some((live, _)) = self.live.as_ref() else {
            return;
        };
        let snapshots = live.snapshots_of(self.open.keys().copied());
        for block in self.open.keys() {
            self.pending
                .push_back(SubscriptionItem::DeltaGap { block_id: *block });
        }
        for snapshot in snapshots {
            self.open.insert(snapshot.block_id, snapshot.upto_delta_seq);
            self.pending
                .push_back(SubscriptionItem::BlockSnapshot(snapshot));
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

    /// Reads everything committed so far.
    async fn catch_up(&mut self) -> Result<(), Error> {
        while self.read_page().await? {}
        Ok(())
    }

    /// Reads one page after `delivered`; returns whether more may follow.
    async fn read_page(&mut self) -> Result<bool, Error> {
        let from = EventSeq::new(self.delivered.saturating_add(1))
            .map_err(|source| session_runtime_err!(Internal, "invalid replay cursor", source))?;
        let page = timeout(
            self.store_deadline,
            self.db.read_events(from, self.page_bytes),
        )
        .await
        .map_err(|_elapsed| Error::timeout())?
        .map_err(|source| Error::session(source, "event replay failed"))?;
        let Some(last) = page.records.last() else {
            // Nothing past `delivered` is committed: stop asking for more.
            self.target = self.delivered;
            self.head_seq = self.head_seq.min(self.delivered);
            return Ok(false);
        };
        self.delivered = last.record().seq().get();
        self.target = self.target.max(self.delivered);
        for record in &page.records {
            self.track(record);
        }
        self.pending
            .push_back(SubscriptionItem::Events(page.records));
        Ok(page.next.is_some())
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
            _ => {}
        }
    }
}

async fn recv_live(
    receiver: Option<&mut tokio::sync::broadcast::Receiver<LiveMsg>>,
) -> Result<LiveMsg, RecvError> {
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}
