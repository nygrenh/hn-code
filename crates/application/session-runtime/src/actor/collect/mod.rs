//! Blob garbage collection in the actor loop (S3-3 §7.4): checks aged digests against
//! the `blobs` rows and removes the unregistered ones through the actor's blob store.
use crate::prelude::*;

use std::{collections::HashSet, future::Future, time::Duration};

use blobs::GcRequest;
use observe_base::tracing::{debug, warn};
use session::re_exports::BlobDigest;
use tokio::time::timeout;

use crate::{BlobsCollected, CollectBlobsRequest};

use super::{SessionActor, now};

impl SessionActor {
    /// One collection from the first digest after open (S3-3 §7.4), bounded by
    /// `blob_gc_lookups_on_open` and in total by `blob_gc_open_deadline`; it stops at
    /// cancellation. Expiry or a failure is logged and never stops the actor; what was
    /// not checked is kept, and a removal already started finishes on the blocking pool.
    pub(super) async fn collect_on_open(&self) {
        let parts = self.config.parts();
        if parts.blob_gc_lookups_on_open == 0 {
            return;
        }
        let request = CollectBlobsRequest {
            after: None,
            max_lookups: parts.blob_gc_lookups_on_open,
            grace: parts.blob_gc_grace,
        };
        let session = self.key.session_id;
        let collected = tokio::select! {
            biased;
            () = self.token.cancelled() => return,
            collected = timeout(parts.blob_gc_open_deadline, self.collect_blobs(request)) => collected,
        };
        let Ok(collected) = collected else {
            warn!(%session, "blob collection at open timed out");
            return;
        };
        match collected {
            Ok(collected) if collected.removed > 0 => {
                debug!(%session, removed = collected.removed, "unreferenced blobs removed at open");
            }
            Ok(_) => {}
            Err(error) => warn!(%session, error = %error, "blobs not collected at open"),
        }
    }

    /// No commit runs meanwhile, so a row checked absent stays absent until the removal;
    /// a put of the same content refreshes the blob under the store's in-flight lock.
    pub(super) async fn collect_blobs(
        &self,
        request: CollectBlobsRequest,
    ) -> Result<BlobsCollected, Error> {
        // Child-owned data can be published before its referencing actor commit.
        if self.turn.is_some()
            || self.summary.is_some()
            || self.job.is_some()
            || self.background.is_some()
            || self.ports.operations.is_active()
        {
            return Ok(BlobsCollected::default());
        }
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
