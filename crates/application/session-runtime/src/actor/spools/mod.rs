//! Spools at recovery and cleanup (S3-3 §6.3): attach to interrupted calls and workspace
//! items, then unlink.
use crate::prelude::*;

use session::{
    SpoolOwner, SpooledOutput, ToolDecision, ToolPhase,
    re_exports::{BlobRef, BoundedText, MediaType, ToolCallId},
};
use tokio::time::timeout;
use work_queue::Lane;

use crate::{SpoolKey, ports::TEXT_MEDIA_TYPE};

use super::SessionActor;

/// The preview of an attached spool, its last bytes.
const PREVIEW_BYTES: usize = 4096;

impl SessionActor {
    /// Tool calls of the running turn that started executing and did not complete.
    pub(super) fn open_tool_calls(&self) -> Vec<SpoolOwner> {
        self.session
            .state()
            .running()
            .map(|running| {
                running
                    .tools()
                    .iter()
                    .filter(|(_, tool)| tool.phase == ToolPhase::Running)
                    .map(|(call, _)| SpoolOwner::ToolCall(*call))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The delegated call that is executing; at most one is.
    pub(super) fn open_script(&self) -> Option<ToolCallId> {
        let running = self.session.state().running()?;
        let mut tools = running.tools().iter();
        tools
            .find(|(_, tool)| {
                tool.parent.is_none()
                    && tool.decision == ToolDecision::Delegated
                    && tool.phase == ToolPhase::Running
            })
            .map(|(call, _)| *call)
    }

    /// Open tool calls and executing workspace items: the spools an interruption attaches.
    pub(super) fn open_spool_owners(&self) -> Vec<SpoolOwner> {
        let mut owners = self.open_tool_calls();
        owners.extend(
            self.session
                .queue()
                .lane_items(&Lane::Workspace)
                .into_iter()
                .filter(|item| item.state().is_executing())
                .map(|item| SpoolOwner::Item(item.id())),
        );
        owners
    }

    /// Publishes the spools of `owners` as blobs, durable before the recovery commit.
    ///
    /// A spool that cannot be read is skipped: the owner stays interrupted without output.
    pub(super) async fn spooled_outputs(&self, owners: &[SpoolOwner]) -> Vec<SpooledOutput> {
        let mut outputs = Vec::new();
        for owner in owners {
            if let Ok(output) = self.publish_spool(*owner).await {
                outputs.push(output);
            }
        }
        outputs
    }

    async fn publish_spool(&self, owner: SpoolOwner) -> Result<SpooledOutput, Error> {
        let key = spool_key(owner);
        if self.ports.operations.owns(key.as_tool_call()) {
            return Err(session_runtime_err!(
                Blob,
                "spool still has a physical owner"
            ));
        }
        let deadline = self.config.parts().store_op_deadline;
        let present = timeout(deadline, self.ports.spools.keys())
            .await
            .map_err(|_elapsed| Error::timeout())??;
        if !present.contains(&key) {
            return Err(session_runtime_err!(Blob, "no spool for the call"));
        }
        let spool = timeout(deadline, self.ports.spools.open(key))
            .await
            .map_err(|_elapsed| Error::timeout())??;
        let published = timeout(deadline, spool.publish())
            .await
            .map_err(|_elapsed| Error::timeout())?
            .map_err(|source| session_runtime_err!(Blob, "spool publish failed", source))?;
        let tail = timeout(deadline, spool.tail(PREVIEW_BYTES))
            .await
            .map_err(|_elapsed| Error::timeout())??;
        let media_type = MediaType::new(TEXT_MEDIA_TYPE)
            .map_err(|source| session_runtime_err!(Internal, "invalid media type", source))?;
        Ok(SpooledOutput {
            owner,
            output: BlobRef {
                digest: published.digest(),
                size: published.size(),
                media_type,
            },
            preview: BoundedText::truncated(&String::from_utf8_lossy(&tail)),
        })
    }

    /// Unlinks every spool not in `keep` and not an open block's; failures leave files
    /// for the next open.
    pub(super) async fn discard_spools(&self, keep: &[SpoolKey]) {
        let deadline = self.config.parts().store_op_deadline;
        let Ok(Ok(keys)) = timeout(deadline, self.ports.spools.keys()).await else {
            return;
        };
        let blocks: Vec<SpoolKey> = self.block_spool_keys().collect();
        for key in keys.into_iter().filter(|key| {
            !keep.contains(key)
                && !blocks.contains(key)
                && !self.ports.operations.owns(key.as_tool_call())
        }) {
            if let Ok(Ok(spool)) = timeout(deadline, self.ports.spools.open(key)).await {
                let _discarded = timeout(deadline, spool.discard()).await;
            }
        }
    }
}

/// The spool file of an owner.
pub(super) const fn spool_key(owner: SpoolOwner) -> SpoolKey {
    match owner {
        SpoolOwner::ToolCall(call) => SpoolKey::from_bytes(call.into_bytes()),
        SpoolOwner::Item(item) => SpoolKey::from_bytes(item.into_bytes()),
    }
}
