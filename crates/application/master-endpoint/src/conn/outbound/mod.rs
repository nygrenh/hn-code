//! The per-connection outbound queue: priority classes, the frame and byte budget, per-sub
//! backlogs and delta coalescing (S3-2 §5.4).
//!
//! Classes, highest first: connection control, responses, then subscription frames
//! round-robin across subs. A sub's frames keep their order, so no delta of a block is
//! sent before its durable start or after its completion. Responses and control frames
//! are never dropped; durable sub frames over the backlog cap reset the sub; deltas over
//! 75 % of the budget are dropped and the caller announces a `DeltaGap`.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use id_base::{BlockId, SummaryId, TurnId};
use observe_base::tracing::warn;
use protocol::{
    BlockDelta, Body, Codec, Corr, FrameHeaderParts, MAX_BODY, MAX_DELTA, ServerBody, SubId,
};
use runtime_base::CancellationToken;
use tokio::sync::{Notify, watch};

/// Deltas are dropped above this share of the budget, in percent.
const DROP_ABOVE: usize = 75;
/// Gapped blocks get snapshots below this share of the budget, in percent.
const RESUME_BELOW: usize = 25;

/// A live subscription's queue identity: the client's id and a per-connection generation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct SubKey {
    pub(crate) sub: SubId,
    pub(crate) generation: u64,
}

/// A latest-value key: a newer frame with the same key replaces the queued one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StateKey {
    Status,
    Usage,
    Progress(TurnId),
    SummaryProgress(SummaryId),
}

/// The result of a subscription push.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Pushed {
    Queued,
    /// Durable backlog over its cap: the caller resets the sub.
    Overflow,
    /// A delta over the budget threshold was not queued.
    Dropped,
    /// The sub or the connection is gone.
    Closed,
}

#[derive(Debug)]
enum Class {
    Durable { through: Option<u64> },
    State(StateKey),
    Delta,
    Exempt,
}

#[derive(Debug)]
enum Payload {
    Frame(Vec<u8>),
    Delta {
        block: BlockId,
        seq: u32,
        text: String,
    },
}

#[derive(Debug)]
struct Item {
    payload: Payload,
    bytes: usize,
    class: Class,
}

#[derive(Debug, Default)]
struct SubQueue {
    items: VecDeque<Item>,
    durable: usize,
    closed: bool,
    sent: u64,
}

enum Popped {
    Frame(Outgoing),
    Skipped,
    Empty,
    End,
}

/// What the writer sends next.
#[derive(Debug)]
pub(crate) struct Outgoing {
    pub(crate) bytes: Vec<u8>,
    /// Close the connection after this frame.
    pub(crate) last: bool,
}

#[derive(Debug, Default)]
struct State {
    control: VecDeque<Vec<u8>>,
    responses: VecDeque<Vec<u8>>,
    subs: BTreeMap<SubKey, SubQueue>,
    cursor: Option<SubKey>,
    frames: usize,
    bytes: usize,
    finishing: bool,
    goodbye: Option<Vec<u8>>,
    done: bool,
    generation: u64,
    gapped: bool,
}

/// Budget limits.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub(crate) frames: usize,
    pub(crate) bytes: usize,
    pub(crate) backlog: usize,
}

/// The queue shared by the reader, workers, pumps and the writer.
pub(crate) struct Outbound {
    state: Mutex<State>,
    wake: Notify,
    room: Notify,
    low: watch::Sender<u64>,
    closed: CancellationToken,
    limits: Limits,
    codec: Arc<dyn Codec>,
}

impl std::fmt::Debug for Outbound {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Outbound")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl Outbound {
    pub(crate) fn new(limits: Limits, codec: Arc<dyn Codec>) -> Self {
        Self {
            state: Mutex::new(State::default()),
            wake: Notify::new(),
            room: Notify::new(),
            low: watch::Sender::new(0),
            closed: CancellationToken::new(),
            limits,
            codec,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Cancelled once the writer stopped; nothing more is sent.
    pub(crate) fn closed(&self) -> &CancellationToken {
        &self.closed
    }

    /// Bumped whenever the budget drains below the snapshot threshold after a drop.
    pub(crate) fn low_watch(&self) -> watch::Receiver<u64> {
        self.low.subscribe()
    }

    /// Whether gapped blocks may get their snapshots now.
    pub(crate) fn is_low(&self) -> bool {
        self.usage(&self.lock()) < RESUME_BELOW
    }

    fn usage(&self, state: &State) -> usize {
        let frames = state.frames.saturating_mul(100) / self.limits.frames.max(1);
        let bytes = state.bytes.saturating_mul(100) / self.limits.bytes.max(1);
        frames.max(bytes)
    }

    /// Queues a connection-control frame (Pong, protocol `Error`).
    pub(crate) fn push_control(&self, frame: Vec<u8>) {
        let mut state = self.lock();
        if state.finishing {
            return;
        }
        state.control.push_back(frame);
        drop(state);
        self.wake.notify_one();
    }

    /// Queues a response or request `Error`.
    pub(crate) fn push_response(&self, frame: Vec<u8>) {
        let mut state = self.lock();
        if state.finishing {
            return;
        }
        state.responses.push_back(frame);
        drop(state);
        self.wake.notify_one();
    }

    /// Opens a queue for `sub`; `sent` is the cursor the subscriber already holds.
    pub(crate) fn open(&self, sub: SubId, sent: u64) -> SubKey {
        let mut state = self.lock();
        state.generation = state.generation.wrapping_add(1);
        let key = SubKey {
            sub,
            generation: state.generation,
        };
        if !state.finishing {
            state.subs.insert(
                key,
                SubQueue {
                    sent,
                    ..SubQueue::default()
                },
            );
        }
        key
    }

    /// Drops a sub's queue and everything still in it (`Unsubscribe`).
    pub(crate) fn remove(&self, key: SubKey) {
        let mut state = self.lock();
        if let Some(queue) = state.subs.remove(&key) {
            Self::forget(&mut state, &queue.items);
        }
        drop(state);
        self.room.notify_waiters();
    }

    fn forget(state: &mut State, items: &VecDeque<Item>) {
        for item in items {
            state.frames = state.frames.saturating_sub(1);
            state.bytes = state.bytes.saturating_sub(item.bytes);
        }
    }

    fn with_open<T>(
        &self,
        key: SubKey,
        closed: T,
        push: impl FnOnce(&mut State, &Limits) -> T,
    ) -> T {
        let mut state = self.lock();
        let open = !state.finishing && state.subs.get(&key).is_some_and(|queue| !queue.closed);
        if !open {
            return closed;
        }
        let result = push(&mut state, &self.limits);
        drop(state);
        self.wake.notify_one();
        result
    }

    fn append(state: &mut State, key: SubKey, item: Item) {
        state.frames = state.frames.saturating_add(1);
        state.bytes = state.bytes.saturating_add(item.bytes);
        if let Some(queue) = state.subs.get_mut(&key) {
            if matches!(item.class, Class::Durable { .. }) {
                queue.durable = queue.durable.saturating_add(1);
            }
            queue.items.push_back(item);
        }
    }

    /// Queues a durable frame; `through` is the last event seq it carries.
    pub(crate) fn push_durable(&self, key: SubKey, frame: Vec<u8>, through: Option<u64>) -> Pushed {
        self.with_open(key, Pushed::Closed, |state, limits| {
            let backlog = state.subs.get(&key).map_or(0, |queue| queue.durable);
            if backlog >= limits.backlog
                || state.frames >= limits.frames
                || state.bytes >= limits.bytes
            {
                return Pushed::Overflow;
            }
            let bytes = frame.len();
            Self::append(
                state,
                key,
                Item {
                    payload: Payload::Frame(frame),
                    bytes,
                    class: Class::Durable { through },
                },
            );
            Pushed::Queued
        })
    }

    /// Queues a latest-value frame, replacing a queued one with the same key.
    pub(crate) fn push_state(&self, key: SubKey, state_key: StateKey, frame: Vec<u8>) -> Pushed {
        self.with_open(key, Pushed::Closed, |state, _limits| {
            if let Some(queue) = state.subs.get_mut(&key) {
                let stale: Vec<usize> = queue
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| matches!(item.class, Class::State(queued) if queued == state_key))
                    .map(|(index, _)| index)
                    .collect();
                let mut removed = VecDeque::new();
                for index in stale.into_iter().rev() {
                    removed.extend(queue.items.remove(index));
                }
                Self::forget(state, &removed);
            }
            let bytes = frame.len();
            Self::append(
                state,
                key,
                Item {
                    payload: Payload::Frame(frame),
                    bytes,
                    class: Class::State(state_key),
                },
            );
            Pushed::Queued
        })
    }

    /// Queues a frame that is never dropped or replaced (`DeltaGap`, `BlockSnapshot`).
    pub(crate) fn push_exempt(&self, key: SubKey, frame: Vec<u8>) -> Pushed {
        self.with_open(key, Pushed::Closed, |state, _limits| {
            let bytes = frame.len();
            Self::append(
                state,
                key,
                Item {
                    payload: Payload::Frame(frame),
                    bytes,
                    class: Class::Exempt,
                },
            );
            Pushed::Queued
        })
    }

    /// Queues a block delta, merged into a queued delta of the same block while the text
    /// stays within 8 KiB; the merged delta carries the seq of its last part.
    pub(crate) fn push_delta(&self, key: SubKey, block: BlockId, seq: u32, text: String) -> Pushed {
        self.with_open(key, Pushed::Closed, |state, _limits| {
            if self.usage(state) > DROP_ABOVE {
                state.gapped = true;
                return Pushed::Dropped;
            }
            if let Some(queue) = state.subs.get_mut(&key)
                && let Some(Item {
                    payload:
                        Payload::Delta {
                            block: queued,
                            seq: queued_seq,
                            text: queued_text,
                        },
                    bytes,
                    ..
                }) = queue.items.back_mut()
                && *queued == block
                && queued_text.len().saturating_add(text.len()) <= MAX_DELTA
            {
                queued_text.push_str(&text);
                *queued_seq = seq;
                *bytes = bytes.saturating_add(text.len());
                state.bytes = state.bytes.saturating_add(text.len());
                return Pushed::Queued;
            }
            let bytes = text.len().saturating_add(64);
            Self::append(
                state,
                key,
                Item {
                    payload: Payload::Delta { block, seq, text },
                    bytes,
                    class: Class::Delta,
                },
            );
            Pushed::Queued
        })
    }

    /// Queues a lossy delta frame (tool arguments or output); dropped like a block delta
    /// over the budget threshold.
    pub(crate) fn push_lossy(&self, key: SubKey, frame: Vec<u8>) -> Pushed {
        self.with_open(key, Pushed::Closed, |state, _limits| {
            if self.usage(state) > DROP_ABOVE {
                state.gapped = true;
                return Pushed::Dropped;
            }
            let bytes = frame.len();
            Self::append(
                state,
                key,
                Item {
                    payload: Payload::Frame(frame),
                    bytes,
                    class: Class::Delta,
                },
            );
            Pushed::Queued
        })
    }

    /// The last event seq the writer sent on this sub.
    pub(crate) fn sent_through(&self, key: SubKey) -> u64 {
        self.lock().subs.get(&key).map_or(0, |queue| queue.sent)
    }

    /// Drops the sub's backlog, queues `frame` (`SubscriptionReset`) and closes the sub.
    pub(crate) fn reset(&self, key: SubKey, frame: Vec<u8>) {
        let mut state = self.lock();
        if state.finishing {
            return;
        }
        if let Some(queue) = state.subs.get_mut(&key) {
            let dropped = std::mem::take(&mut queue.items);
            queue.durable = 0;
            queue.closed = true;
            Self::forget(&mut state, &dropped);
        }
        let bytes = frame.len();
        Self::append(
            &mut state,
            key,
            Item {
                payload: Payload::Frame(frame),
                bytes,
                class: Class::Exempt,
            },
        );
        drop(state);
        self.wake.notify_one();
        self.room.notify_waiters();
    }

    /// Queues `frame` (`SubscriptionEnded`) after the backlog and closes the sub.
    pub(crate) fn end(&self, key: SubKey, frame: Vec<u8>) {
        let mut state = self.lock();
        if state.finishing || !state.subs.contains_key(&key) {
            return;
        }
        let bytes = frame.len();
        Self::append(
            &mut state,
            key,
            Item {
                payload: Payload::Frame(frame),
                bytes,
                class: Class::Exempt,
            },
        );
        if let Some(queue) = state.subs.get_mut(&key) {
            queue.closed = true;
        }
        drop(state);
        self.wake.notify_one();
    }

    /// Waits until the sub's durable backlog is at most half its cap (pull pacing).
    pub(crate) async fn room(&self, key: SubKey) {
        loop {
            let notified = self.room.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let state = self.lock();
                let fits = state
                    .subs
                    .get(&key)
                    .is_none_or(|queue| queue.closed || queue.durable <= self.limits.backlog / 2);
                if fits || state.finishing {
                    return;
                }
            }
            notified.await;
        }
    }

    /// Stops accepting frames; the writer sends control frames and responses, then
    /// `goodbye` if any, then closes.
    pub(crate) fn finish(&self, goodbye: Option<Vec<u8>>) {
        let mut state = self.lock();
        if state.finishing {
            return;
        }
        state.finishing = true;
        state.goodbye = goodbye;
        let subs = std::mem::take(&mut state.subs);
        for queue in subs.values() {
            Self::forget(&mut state, &queue.items);
        }
        drop(state);
        self.wake.notify_one();
        self.room.notify_waiters();
    }

    /// Marks the writer gone; every later push is ignored.
    pub(crate) fn writer_stopped(&self) {
        let mut state = self.lock();
        state.finishing = true;
        state.done = true;
        state.subs.clear();
        state.control.clear();
        state.responses.clear();
        drop(state);
        self.closed.cancel();
        self.room.notify_waiters();
    }

    /// The next frame to send, highest class first; `None` once the queue is finished.
    pub(crate) async fn next(&self) -> Option<Outgoing> {
        loop {
            match self.pop() {
                Popped::Frame(outgoing) => return Some(outgoing),
                Popped::End => return None,
                Popped::Skipped => {}
                Popped::Empty => self.wake.notified().await,
            }
        }
    }

    fn pop(&self) -> Popped {
        let mut state = self.lock();
        if state.done {
            return Popped::End;
        }
        if let Some(bytes) = state.control.pop_front() {
            return Popped::Frame(Outgoing { bytes, last: false });
        }
        if let Some(bytes) = state.responses.pop_front() {
            return Popped::Frame(Outgoing { bytes, last: false });
        }
        if state.finishing {
            state.done = true;
            return match state.goodbye.take() {
                Some(bytes) => Popped::Frame(Outgoing { bytes, last: true }),
                None => Popped::End,
            };
        }
        let Some((key, item)) = Self::pop_sub(&mut state) else {
            return Popped::Empty;
        };
        state.frames = state.frames.saturating_sub(1);
        state.bytes = state.bytes.saturating_sub(item.bytes);
        let drained = state.gapped && self.usage(&state) < RESUME_BELOW;
        if drained {
            state.gapped = false;
        }
        drop(state);
        if matches!(item.class, Class::Durable { .. }) {
            self.room.notify_waiters();
        }
        if drained {
            self.low
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
        let bytes = match item.payload {
            Payload::Frame(bytes) => bytes,
            Payload::Delta { block, seq, text } => {
                match self.encode_delta(key.sub, block, seq, text) {
                    Some(bytes) => bytes,
                    None => return Popped::Skipped,
                }
            }
        };
        Popped::Frame(Outgoing { bytes, last: false })
    }

    fn pop_sub(state: &mut State) -> Option<(SubKey, Item)> {
        let start = state.cursor;
        let keys: Vec<SubKey> = state
            .subs
            .keys()
            .copied()
            .filter(|key| start.is_none_or(|start| *key > start))
            .chain(
                state
                    .subs
                    .keys()
                    .copied()
                    .filter(|key| start.is_some_and(|start| *key <= start)),
            )
            .collect();
        for key in keys {
            let Some(queue) = state.subs.get_mut(&key) else {
                continue;
            };
            let Some(item) = queue.items.pop_front() else {
                if queue.closed {
                    state.subs.remove(&key);
                }
                continue;
            };
            if let Class::Durable { through } = item.class {
                queue.durable = queue.durable.saturating_sub(1);
                if let Some(through) = through {
                    queue.sent = through;
                }
            }
            if queue.closed && queue.items.is_empty() {
                state.subs.remove(&key);
            }
            state.cursor = Some(key);
            return Some((key, item));
        }
        None
    }

    fn encode_delta(&self, sub: SubId, block: BlockId, seq: u32, text: String) -> Option<Vec<u8>> {
        let body = Body::Server(ServerBody::BlockDelta(BlockDelta {
            block_id: block,
            delta_seq: seq,
            text,
        }));
        let parts = FrameHeaderParts {
            corr: Corr(0),
            sub,
            ..FrameHeaderParts::default()
        };
        match self.codec.encode(parts, &body, MAX_BODY) {
            Ok(frame) => Some(frame.into_vec()),
            Err(error) => {
                warn!(error = %error, "block delta not encoded");
                None
            }
        }
    }
}
