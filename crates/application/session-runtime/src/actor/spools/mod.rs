//! Spools at recovery and cleanup (S3-3 §6.3): attach to interrupted calls, then unlink.
use crate::prelude::*;

use session::{
    SpooledOutput, ToolPhase,
    re_exports::{BlobRef, BoundedText, MediaType, ToolCallId},
};
use tokio::time::timeout;

use crate::{SpoolKey, ports::TEXT_MEDIA_TYPE};

use super::SessionActor;

/// The preview of an attached spool, its last bytes.
const PREVIEW_BYTES: usize = 4096;

impl SessionActor {
    /// Tool calls of the running turn that started executing and did not complete.
    pub(super) fn open_tool_calls(&self) -> Vec<ToolCallId> {
        self.session
            .state()
            .running()
            .map(|running| {
                running
                    .tools()
                    .iter()
                    .filter(|(_, tool)| tool.phase == ToolPhase::Running)
                    .map(|(call, _)| *call)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Publishes the spools of `calls` as blobs, durable before the recovery commit.
    ///
    /// A spool that cannot be read is skipped: the call stays interrupted without output.
    pub(super) async fn spooled_outputs(&self, calls: &[ToolCallId]) -> Vec<SpooledOutput> {
        let mut outputs = Vec::new();
        for call in calls {
            if let Ok(output) = self.publish_spool(*call).await {
                outputs.push(output);
            }
        }
        outputs
    }

    async fn publish_spool(&self, call: ToolCallId) -> Result<SpooledOutput, Error> {
        let deadline = self.config.parts().store_op_deadline;
        let present = timeout(deadline, self.ports.spools.keys())
            .await
            .map_err(|_elapsed| Error::timeout())??;
        if !present.contains(&SpoolKey::from(call)) {
            return Err(session_runtime_err!(Blob, "no spool for the call"));
        }
        let spool = timeout(deadline, self.ports.spools.open(call.into()))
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
            tool_call_id: call,
            output: BlobRef {
                digest: published.digest(),
                size: published.size(),
                media_type,
            },
            preview: BoundedText::truncated(&String::from_utf8_lossy(&tail)),
        })
    }

    /// Unlinks every spool not in `keep`; failures leave files for the next open.
    pub(super) async fn discard_spools(&self, keep: &[SpoolKey]) {
        let deadline = self.config.parts().store_op_deadline;
        let Ok(Ok(keys)) = timeout(deadline, self.ports.spools.keys()).await else {
            return;
        };
        for key in keys.into_iter().filter(|key| !keep.contains(key)) {
            if let Ok(Ok(spool)) = timeout(deadline, self.ports.spools.open(key)).await {
                let _discarded = timeout(deadline, spool.discard()).await;
            }
        }
    }
}
