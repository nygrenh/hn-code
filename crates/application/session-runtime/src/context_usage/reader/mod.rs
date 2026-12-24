//! Reads one branch for the turn engine, within a deadline.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::re_exports::BoxFuture;
use session::{
    ContextLimits, ContextRead, ContextView, SessionDb,
    re_exports::{BlobRef, TurnId},
};
use tokio::time::timeout;
use turn_engine::{ContextReads, ParentEnd};

use crate::{SessionBlobs, port::port_error};

mod parent;

/// The branch that ends with `leaf`; without one it is empty.
pub(crate) struct BranchReader {
    pub(crate) db: Arc<dyn SessionDb>,
    pub(crate) blobs: Arc<dyn SessionBlobs>,
    pub(crate) leaf: Option<TurnId>,
    pub(crate) deadline: Duration,
}

impl ContextReads for BranchReader {
    fn read_context(
        &self,
        limits: ContextLimits,
    ) -> BoxFuture<'_, Result<ContextRead, turn_engine::Error>> {
        Box::pin(async move {
            let Some(leaf) = self.leaf else {
                return Ok(ContextRead::Fits(ContextView {
                    root: None,
                    turns: Vec::new(),
                }));
            };
            timeout(self.deadline, self.db.read_context(leaf, limits))
                .await
                .map_err(|_elapsed| port_error("context read timed out"))?
                .map_err(|source| turn_engine::Error::port("context read failed", source))
        })
    }

    fn parent_end(
        &self,
        turn: TurnId,
    ) -> BoxFuture<'_, Result<Option<ParentEnd>, turn_engine::Error>> {
        Box::pin(async move {
            timeout(self.deadline, parent::end(&*self.db, turn))
                .await
                .map_err(|_elapsed| port_error("parent turn read timed out"))?
                .map_err(|source| turn_engine::Error::port("parent turn read failed", source))
        })
    }

    fn read_blob(
        &self,
        blob: BlobRef,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Option<Vec<u8>>, turn_engine::Error>> {
        Box::pin(async move {
            timeout(self.deadline, self.blobs.read_prefix(&blob, max_bytes))
                .await
                .map_err(|_elapsed| port_error("blob read timed out"))?
                .map_err(|source| turn_engine::Error::port("blob read failed", source))
        })
    }
}
