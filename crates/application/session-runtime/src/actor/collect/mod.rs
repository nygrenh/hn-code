//! Blob garbage collection in the actor loop (S3-3 §7.4): checks aged digests against
//! the `blobs` rows and removes the unregistered ones through the actor's blob store.
use crate::prelude::*;

use std::{collections::HashSet, future::Future, time::Duration};

use blobs::GcRequest;
use session::re_exports::BlobDigest;
use tokio::time::timeout;

use crate::{BlobsCollected, CollectBlobsRequest};

use super::{SessionActor, now};

impl SessionActor {
    /// No commit runs meanwhile, so a row checked absent stays absent until the removal;
    /// a put of the same content refreshes the blob under the store's in-flight lock.
    pub(super) async fn collect_blobs(
        &self,
        request: CollectBlobsRequest,
    ) -> Result<BlobsCollected, Error> {
        let CollectBlobsRequest {
            after,
            max_lookups,
            grace,
        } = request;
        let deadline = self.config.parts().store_op_deadline;
        let entries = bounded_blob(deadline, self.ports.blobs.list()).await?;
        let at = now()?;
        let cutoff = at
            .checked_sub(grace)
            .map_or(i64::MIN, |cutoff| cutoff.unix_millis());
        let mut aged: Vec<BlobDigest> = entries
            .iter()
            .filter(|entry| entry.modified().unix_millis() <= cutoff)
            .map(|entry| entry.info().digest())
            .filter(|digest| after.is_none_or(|after| *digest > after))
            .collect();
        aged.sort_unstable();
        let stopped_at = (aged.len() > max_lookups)
            .then(|| aged.get(max_lookups.saturating_sub(1)).copied())
            .flatten();
        aged.truncate(max_lookups);
        let mut collected = BlobsCollected {
            lookups: aged.len(),
            removed: 0,
            stopped_at,
        };
        let mut keep: HashSet<BlobDigest> =
            entries.iter().map(|entry| entry.info().digest()).collect();
        let mut unregistered = 0_usize;
        for digest in &aged {
            if self
                .read(self.db.blob(*digest), "blob row not read")
                .await?
                .is_none()
            {
                keep.remove(digest);
                unregistered += 1;
            }
        }
        if unregistered > 0 {
            let request = GcRequest::new(keep, grace, at);
            let report = bounded_blob(deadline, self.ports.blobs.collect_garbage(request)).await?;
            collected.removed = report.removed().len();
        }
        Ok(collected)
    }
}

/// Bounds a blob store call; a timeout is a `Blob` error, which does not stop the actor.
async fn bounded_blob<T>(
    deadline: Duration,
    call: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    timeout(deadline, call)
        .await
        .map_err(|_elapsed| session_runtime_err!(Blob, "blob store call timed out"))?
}
