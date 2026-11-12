//! Open-block buffers and the ephemeral delta broadcast (S3-3 §6.2).
//!
//! The turn port appends and publishes under one lock, and a subscriber snapshots and
//! subscribes under the same lock, so it sees exactly the deltas after its snapshot.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

use session::re_exports::{BlockId, BlockKind, TurnId};
use tokio::sync::broadcast;
use turn_engine::TurnPhase;

use crate::BlockSnapshot;

/// Largest text of one published delta, the wire's `BlockDelta` bound.
pub(crate) const MAX_DELTA_BYTES: usize = 8 * 1024;
/// Text kept in memory per open block.
const BUFFER_BYTES: usize = 64 * 1024;
/// Largest snapshot tail.
const SNAPSHOT_BYTES: usize = 24 * 1024;

/// One ephemeral publication.
#[derive(Clone, Debug)]
pub(crate) enum LiveMsg {
    /// Text of an open block; `seq` is contiguous per block from 1.
    Delta {
        block: BlockId,
        seq: u32,
        text: String,
    },
    /// The running turn's phase.
    Progress {
        turn: TurnId,
        round: u32,
        phase: TurnPhase,
    },
}

/// One open block's bounded buffer.
#[derive(Debug)]
struct Buffer {
    turn: TurnId,
    kind: BlockKind,
    last_seq: u32,
    tail: String,
    total: u64,
}

#[derive(Debug)]
struct Inner {
    blocks: BTreeMap<BlockId, Buffer>,
    tx: broadcast::Sender<LiveMsg>,
}

/// The actor's open blocks, shared with its turn port.
#[derive(Debug)]
pub(crate) struct Live {
    inner: Mutex<Inner>,
}

impl Live {
    pub(crate) fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self {
            inner: Mutex::new(Inner {
                blocks: BTreeMap::new(),
                tx,
            }),
        }
    }

    // A panic while holding the lock leaves at worst a short buffer; deltas are lossy.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts buffering a block once its `BlockStarted` committed.
    pub(crate) fn open(&self, block: BlockId, turn: TurnId, kind: BlockKind) {
        self.lock().blocks.insert(
            block,
            Buffer {
                turn,
                kind,
                last_seq: 0,
                tail: String::new(),
                total: 0,
            },
        );
    }

    /// Stops buffering a block once its end committed.
    pub(crate) fn close(&self, block: BlockId) {
        self.lock().blocks.remove(&block);
    }

    /// Drops every buffer: the turn ended.
    pub(crate) fn clear(&self) {
        self.lock().blocks.clear();
    }

    /// Returns the whole text of a block when nothing was dropped from its front.
    pub(crate) fn full_text(&self, block: BlockId) -> Option<String> {
        let inner = self.lock();
        let buffer = inner.blocks.get(&block)?;
        let complete = u64::try_from(buffer.tail.len()).is_ok_and(|len| len == buffer.total);
        (complete && !buffer.tail.is_empty()).then(|| buffer.tail.clone())
    }

    /// Appends text to an open block and publishes it in chunks of at most
    /// [`MAX_DELTA_BYTES`]. Text for a block that is not open is dropped.
    pub(crate) fn delta(&self, block: BlockId, text: &str) {
        let mut inner = self.lock();
        let Inner { blocks, tx } = &mut *inner;
        let Some(buffer) = blocks.get_mut(&block) else {
            return;
        };
        for chunk in chunks(text, MAX_DELTA_BYTES) {
            buffer.last_seq = buffer.last_seq.saturating_add(1);
            buffer.total = buffer
                .total
                .saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
            buffer.tail.push_str(chunk);
            trim_front(&mut buffer.tail, BUFFER_BYTES);
            // No receiver is not an error: nobody is watching.
            let _no_receivers = tx.send(LiveMsg::Delta {
                block,
                seq: buffer.last_seq,
                text: chunk.to_owned(),
            });
        }
    }

    /// Publishes the running turn's phase.
    pub(crate) fn progress(&self, turn: TurnId, round: u32, phase: TurnPhase) {
        let inner = self.lock();
        let _no_receivers = inner.tx.send(LiveMsg::Progress { turn, round, phase });
    }

    /// Snapshots every open block and subscribes, atomically.
    pub(crate) fn subscribe(&self) -> (Vec<BlockSnapshot>, broadcast::Receiver<LiveMsg>) {
        let inner = self.lock();
        let snapshots = inner
            .blocks
            .iter()
            .map(|(block, buffer)| snapshot(*block, buffer))
            .collect();
        (snapshots, inner.tx.subscribe())
    }

    /// Snapshots the open blocks among `blocks`.
    pub(crate) fn snapshots_of(&self, blocks: impl Iterator<Item = BlockId>) -> Vec<BlockSnapshot> {
        let inner = self.lock();
        blocks
            .filter_map(|block| {
                inner
                    .blocks
                    .get(&block)
                    .map(|buffer| snapshot(block, buffer))
            })
            .collect()
    }
}

fn snapshot(block: BlockId, buffer: &Buffer) -> BlockSnapshot {
    let mut text = buffer.tail.clone();
    trim_front(&mut text, SNAPSHOT_BYTES);
    let kept = u64::try_from(text.len()).unwrap_or(u64::MAX);
    BlockSnapshot {
        turn_id: buffer.turn,
        block_id: block,
        kind: buffer.kind,
        upto_delta_seq: buffer.last_seq,
        omitted_prefix_bytes: buffer.total.saturating_sub(kept),
        text,
    }
}

/// Keeps at most `max` bytes from the end, cut on a char boundary.
fn trim_front(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    let mut cut = text.len() - max;
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    text.drain(..cut);
}

/// Splits `text` into pieces of at most `max` bytes on char boundaries.
pub(crate) fn chunks(text: &str, max: usize) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut end = rest.len().min(max);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        // A char wider than `max` still goes out whole.
        if end == 0 {
            end = rest.chars().next().map_or(rest.len(), char::len_utf8);
        }
        let (head, tail) = rest.split_at(end);
        rest = tail;
        Some(head)
    })
}
