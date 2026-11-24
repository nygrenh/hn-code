//! Spill state of an open block: text that left the in-memory tail for the block's spool.
use crate::prelude::*;

use session::re_exports::BlockId;

use super::{Live, len64};

/// Spill text waiting for the actor's write; beyond it the block's prefix is lost.
const PENDING_BYTES: usize = 1024 * 1024;

/// The block text that left `tail`: written to the spool, or waiting for the actor.
#[derive(Debug, Default)]
pub(super) struct Spill {
    pending: String,
    written: u64,
    /// A spill overflowed or failed; the block's prefix is gone.
    lost: bool,
}

/// An open block's text outside the spool: `written` spooled bytes come first.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Partial {
    pub(crate) written: u64,
    pub(crate) rest: String,
}

impl Live {
    /// Returns the block's text outside the spool; `None` once its prefix was lost or
    /// when it has no text.
    pub(crate) fn partial(&self, block: BlockId) -> Option<Partial> {
        let inner = self.lock();
        let buffer = inner.blocks.get(&block)?;
        let spill = &buffer.spill;
        let rest = format!("{}{}", spill.pending, buffer.tail);
        let held = spill.written.saturating_add(len64(rest.len()));
        (!spill.lost && held == buffer.total && held > 0).then_some(Partial {
            written: spill.written,
            rest,
        })
    }

    /// Takes every block's pending spill text; the caller appends it to the block's spool.
    pub(crate) fn take_spills(&self) -> Vec<(BlockId, String)> {
        let mut inner = self.lock();
        inner
            .blocks
            .iter_mut()
            .filter(|(_, buffer)| !buffer.spill.lost && !buffer.spill.pending.is_empty())
            .map(|(block, buffer)| {
                let text = std::mem::take(&mut buffer.spill.pending);
                buffer.spill.written = buffer.spill.written.saturating_add(len64(text.len()));
                (*block, text)
            })
            .collect()
    }

    /// Records that a block's spill failed: its prefix is gone.
    pub(crate) fn spill_lost(&self, block: BlockId) {
        if let Some(buffer) = self.lock().blocks.get_mut(&block) {
            buffer.spill.lost = true;
            buffer.spill.pending = String::new();
        }
    }

    /// Resolves once spill text waits for the actor.
    pub(crate) async fn spill_wanted(&self) {
        self.spill.notified().await;
    }
}

impl Spill {
    /// Queues `front` for the spool; returns whether the actor should write.
    pub(super) fn push(&mut self, front: &str) -> bool {
        if self.lost || front.is_empty() {
            return false;
        }
        if self.pending.len().saturating_add(front.len()) > PENDING_BYTES {
            self.lost = true;
            self.pending = String::new();
            return false;
        }
        self.pending.push_str(front);
        true
    }
}

/// Removes and returns the front beyond `max` bytes from the end, cut on a char boundary.
pub(super) fn split_front(text: &mut String, max: usize) -> String {
    if text.len() <= max {
        return String::new();
    }
    let mut cut = text.len() - max;
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    text.drain(..cut).collect()
}
