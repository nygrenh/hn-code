//! Open-block spill files (S3-3 §6.2): text beyond the in-memory buffer goes to the
//! block's spool, so an aborted turn still commits the whole partial block.
use crate::prelude::*;

use std::sync::Arc;

use session::re_exports::BlockId;
use tokio::time::timeout;

use crate::{SessionSpool, SpoolKey};

use super::SessionActor;

impl SessionActor {
    /// Appends every block's pending spill text; a failed block loses its prefix.
    pub(super) async fn flush_spills(&mut self) {
        for (block, text) in self.live.take_spills() {
            if self.append_spill(block, text).await.is_err() {
                self.live.spill_lost(block);
            }
        }
    }

    async fn append_spill(&mut self, block: BlockId, text: String) -> Result<(), Error> {
        let deadline = self.config.parts().store_op_deadline;
        let spool = match self.block_spools.get(&block) {
            Some(spool) => Arc::clone(spool),
            None => {
                let spool = timeout(deadline, self.ports.spools.open(block_key(block)))
                    .await
                    .map_err(|_elapsed| spill_error())??;
                self.block_spools.insert(block, Arc::clone(&spool));
                spool
            }
        };
        timeout(deadline, spool.append(text.into_bytes()))
            .await
            .map_err(|_elapsed| spill_error())?
            .map_err(|source| session_runtime_err!(Blob, "block spill failed", source))
    }

    /// The whole text of an open block: its spooled prefix, then what memory holds.
    /// `None` when the prefix was lost or cannot be read back in full.
    pub(super) async fn block_text(&self, block: BlockId) -> Option<String> {
        let partial = self.live.partial(block)?;
        if partial.written == 0 {
            return Some(partial.rest);
        }
        let spool = self.block_spools.get(&block)?;
        let wanted = usize::try_from(partial.written).ok()?;
        let deadline = self.config.parts().store_op_deadline;
        let prefix = timeout(deadline, spool.tail(wanted)).await.ok()?.ok()?;
        // A truncated or overgrown spool no longer matches the buffer.
        if prefix.len() != wanted {
            return None;
        }
        let mut text = String::from_utf8(prefix).ok()?;
        text.push_str(&partial.rest);
        Some(text)
    }

    /// Removes a completed block's spool; a failure leaves it for the turn's cleanup.
    pub(super) async fn discard_block_spool(&mut self, block: BlockId) {
        if let Some(spool) = self.block_spools.remove(&block) {
            let deadline = self.config.parts().store_op_deadline;
            let _discarded = timeout(deadline, spool.discard()).await;
        }
    }

    /// The spools of open blocks, kept by mid-turn cleanup.
    pub(super) fn block_spool_keys(&self) -> impl Iterator<Item = SpoolKey> + '_ {
        self.block_spools.keys().copied().map(block_key)
    }
}

/// The spool of an open block; block ids share the spool namespace with calls and items.
pub(super) const fn block_key(block: BlockId) -> SpoolKey {
    SpoolKey::from_bytes(block.into_bytes())
}

fn spill_error() -> Error {
    session_runtime_err!(Blob, "block spill timed out")
}

/// The type the actor keeps per spilled block.
pub(super) type BlockSpool = Arc<dyn SessionSpool>;
