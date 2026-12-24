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

use tokio::sync::Notify;

use exec::OutputStream;
use session::re_exports::{BlockId, BlockKind, SummaryId, ToolCallId, TurnId};
use tokio::sync::broadcast;
use turn_engine::TurnPhase;

use crate::{BlockSnapshot, SpoolKey};

pub use output::OutputChunk;

use output::{Output, len64};
use spill::{Spill, split_front};

mod output;
mod spill;

/// Largest text of one published delta, the wire's `BlockDelta` bound.
pub(crate) const MAX_DELTA_BYTES: usize = 8 * 1024;
/// Text kept in memory per open block; older text is spilled to the block's spool.
const BUFFER_BYTES: usize = 64 * 1024;
/// Largest snapshot tail.
const SNAPSHOT_BYTES: usize = 24 * 1024;
/// Calls whose argument deltas are numbered; older ones are forgotten.
const MAX_ARG_CALLS: usize = 64;

/// One ephemeral publication.
#[derive(Clone, Debug)]
pub(crate) enum LiveMsg {
    /// Text of an open block; `seq` is contiguous per block from 1.
    Delta {
        block: BlockId,
        seq: u32,
        text: String,
    },
    /// The phase of the running turn or summary.
    Progress(Progress),
    /// Argument text of a call not yet requested; `seq` is contiguous per call from 1.
    ToolArgs {
        tool_call: ToolCallId,
        seq: u32,
        json: String,
    },
    /// Process output at its stream offset.
    Output(OutputChunk),
}

/// What holds the turn lane: a turn in a round, or a summary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProgressOf {
    Turn(TurnId, u32),
    Summary(SummaryId),
}

/// What the running turn or summary does now.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Progress {
    pub(crate) of: ProgressOf,
    pub(crate) phase: TurnPhase,
}

/// What a subscriber starts from: the current phase, open blocks and running outputs.
#[derive(Debug, Default)]
pub(crate) struct LiveSnapshot {
    pub(crate) progress: Option<Progress>,
    pub(crate) blocks: Vec<BlockSnapshot>,
    pub(crate) outputs: Vec<OutputChunk>,
}

/// One open block's bounded buffer.
#[derive(Debug)]
struct Buffer {
    turn: TurnId,
    kind: BlockKind,
    last_seq: u32,
    tail: String,
    total: u64,
    spill: Spill,
}

#[derive(Debug)]
struct Inner {
    progress: Option<Progress>,
    blocks: BTreeMap<BlockId, Buffer>,
    outputs: BTreeMap<SpoolKey, Output>,
    args: BTreeMap<ToolCallId, u32>,
    tx: broadcast::Sender<LiveMsg>,
}

/// The actor's open blocks and running outputs, shared with its children.
#[derive(Debug)]
pub(crate) struct Live {
    inner: Mutex<Inner>,
    /// Wakes the actor to write pending spill text.
    spill: Notify,
}

impl Live {
    pub(crate) fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self {
            inner: Mutex::new(Inner {
                progress: None,
                blocks: BTreeMap::new(),
                outputs: BTreeMap::new(),
                args: BTreeMap::new(),
                tx,
            }),
            spill: Notify::new(),
        }
    }

    /// Starts keeping the output tails of `key`, before its process runs.
    pub(crate) fn open_output(&self, key: SpoolKey) {
        self.lock().outputs.entry(key).or_default();
    }

    /// Stops keeping the output of `key` once its completion committed.
    pub(crate) fn close_output(&self, key: SpoolKey) {
        self.lock().outputs.remove(&key);
    }

    /// Publishes output at its stream `offset`, in chunks of at most [`MAX_DELTA_BYTES`].
    /// Output of a key that is not open is dropped.
    pub(crate) fn output_at(&self, key: SpoolKey, stream: OutputStream, offset: u64, data: &[u8]) {
        let mut inner = self.lock();
        let Inner { outputs, tx, .. } = &mut *inner;
        let Some(output) = outputs.get_mut(&key) else {
            return;
        };
        output.place(stream, offset, data);
        let mut at = offset;
        for piece in data.chunks(MAX_DELTA_BYTES) {
            let _no_receivers = tx.send(LiveMsg::Output(OutputChunk {
                tool_call_id: key.as_tool_call(),
                stream,
                offset: at,
                data: piece.to_vec(),
            }));
            at = at.saturating_add(len64(piece.len()));
        }
    }

    /// Publishes output appended to the end of its stream.
    pub(crate) fn output_appended(&self, key: SpoolKey, stream: OutputStream, data: &[u8]) {
        let offset = {
            let mut inner = self.lock();
            match inner.outputs.get_mut(&key) {
                Some(output) => output.end(stream),
                None => return,
            }
        };
        self.output_at(key, stream, offset, data);
    }

    /// Publishes argument text of a call, numbered per call.
    pub(crate) fn tool_args(&self, tool_call: ToolCallId, json: String) {
        let mut inner = self.lock();
        let Inner { args, tx, .. } = &mut *inner;
        if !args.contains_key(&tool_call) && args.len() >= MAX_ARG_CALLS {
            args.pop_first();
        }
        let seq = args.entry(tool_call).or_insert(0);
        for piece in chunks(&json, MAX_DELTA_BYTES) {
            *seq = seq.saturating_add(1);
            let _no_receivers = tx.send(LiveMsg::ToolArgs {
                tool_call,
                seq: *seq,
                json: piece.to_owned(),
            });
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
                spill: Spill::default(),
            },
        );
    }

    /// Stops buffering a block once its end committed.
    pub(crate) fn close(&self, block: BlockId) {
        self.lock().blocks.remove(&block);
    }

    /// Drops the turn's buffers: the turn ended. Outputs of other keys stay.
    pub(crate) fn clear(&self, keep: Option<SpoolKey>) {
        let mut inner = self.lock();
        inner.progress = None;
        inner.blocks.clear();
        inner.args.clear();
        inner.outputs.retain(|key, _| Some(*key) == keep);
    }

    /// Appends text to an open block and publishes it in chunks of at most
    /// [`MAX_DELTA_BYTES`]. Text beyond [`BUFFER_BYTES`] moves to the spill.
    /// Text for a block that is not open is dropped.
    pub(crate) fn delta(&self, block: BlockId, text: &str) {
        let wake = {
            let mut inner = self.lock();
            let Inner { blocks, tx, .. } = &mut *inner;
            let Some(buffer) = blocks.get_mut(&block) else {
                return;
            };
            let mut wake = false;
            for chunk in chunks(text, MAX_DELTA_BYTES) {
                buffer.last_seq = buffer.last_seq.saturating_add(1);
                buffer.total = buffer.total.saturating_add(len64(chunk.len()));
                buffer.tail.push_str(chunk);
                let front = split_front(&mut buffer.tail, BUFFER_BYTES);
                wake |= buffer.spill.push(&front);
                // No receiver is not an error: nobody is watching.
                let _no_receivers = tx.send(LiveMsg::Delta {
                    block,
                    seq: buffer.last_seq,
                    text: chunk.to_owned(),
                });
            }
            wake
        };
        if wake {
            self.spill.notify_one();
        }
    }

    /// Forgets the phase of a summary that ended.
    pub(crate) fn end_progress(&self) {
        self.lock().progress = None;
    }

    /// Publishes the phase of the running turn or summary.
    pub(crate) fn progress(&self, of: ProgressOf, phase: TurnPhase) {
        let progress = Progress { of, phase };
        let mut inner = self.lock();
        inner.progress = Some(progress);
        let _no_receivers = inner.tx.send(LiveMsg::Progress(progress));
    }

    /// Returns what the running turn or summary does now.
    pub(crate) fn current_progress(&self) -> Option<Progress> {
        self.lock().progress
    }

    /// Snapshots the phase, every open block and running output and subscribes, atomically.
    pub(crate) fn subscribe(&self) -> (LiveSnapshot, broadcast::Receiver<LiveMsg>) {
        let inner = self.lock();
        let blocks = inner
            .blocks
            .iter()
            .map(|(block, buffer)| snapshot(*block, buffer))
            .collect();
        let outputs = inner
            .outputs
            .iter()
            .flat_map(|(key, output)| output.snapshot(key.as_tool_call(), MAX_DELTA_BYTES))
            .collect();
        let snapshot = LiveSnapshot {
            progress: inner.progress,
            blocks,
            outputs,
        };
        (snapshot, inner.tx.subscribe())
    }

    /// Snapshots the running outputs among `calls`, for a gap resync.
    pub(crate) fn outputs_of(&self, calls: impl Iterator<Item = ToolCallId>) -> Vec<OutputChunk> {
        let inner = self.lock();
        calls
            .filter_map(|call| {
                inner
                    .outputs
                    .get(&SpoolKey::from(call))
                    .map(|output| output.snapshot(call, MAX_DELTA_BYTES))
            })
            .flatten()
            .collect()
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
    drop(split_front(text, max));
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
