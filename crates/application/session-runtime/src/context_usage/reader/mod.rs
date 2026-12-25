//! Reads one branch for the turn engine, within a deadline.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{sync::Arc, time::Duration};

use agent::re_exports::BoxFuture;
use session::{
    ContextView, ReadFrom, SessionDb, ThinkingRead,
    re_exports::{BlobRef, TurnId},
};
use tokio::time::timeout;
use turn_engine::{ContextReads, ParentEnd};

use crate::{SessionBlobs, port::port_error};

mod parent;

/// A conversation: the turns up to a leaf, and where reading them starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Branch {
    /// `None` is an empty conversation.
    pub(crate) leaf: Option<TurnId>,
    pub(crate) from: ReadFrom,
}

impl Branch {
    /// The conversation up to `leaf` as its model reads it.
    pub(crate) const fn at(leaf: Option<TurnId>) -> Self {
        Self {
            leaf,
            from: ReadFrom::Exit,
        }
    }
}

/// Reads one branch.
pub(crate) struct BranchReader {
    pub(crate) db: Arc<dyn SessionDb>,
    pub(crate) blobs: Arc<dyn SessionBlobs>,
    pub(crate) branch: Branch,
    pub(crate) deadline: Duration,
}

impl ContextReads for BranchReader {
    fn read_context(
        &self,
        thinking: ThinkingRead,
    ) -> BoxFuture<'_, Result<ContextView, turn_engine::Error>> {
        Box::pin(async move {
            let Branch { leaf, from } = self.branch;
            let Some(leaf) = leaf else {
                return Ok(ContextView {
                    root: None,
                    turns: Vec::new(),
                    failed_summary: None,
                });
            };
            timeout(self.deadline, self.db.read_context(leaf, from, thinking))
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
