//! Blob garbage collection inside the actor (S3-3 §7.4).
use crate::prelude::*;

use std::time::Duration;

use session::re_exports::BlobDigest;
use tokio::sync::oneshot;

use crate::{Inbox, SessionHandle};

use super::{Control, receive, send};

/// One bounded blob collection (control inbox).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CollectBlobsRequest {
    /// Only digests after this one are checked; `None` starts at the first.
    pub after: Option<BlobDigest>,
    /// At most this many `blobs` rows are looked up.
    pub max_lookups: usize,
    /// Blobs written or refreshed within this long are kept unchecked.
    pub grace: Duration,
}

/// What one collection did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BlobsCollected {
    /// `blobs` rows looked up.
    pub lookups: usize,
    /// Blob files removed.
    pub removed: usize,
    /// The last digest checked when aged digests remain unchecked.
    pub stopped_at: Option<BlobDigest>,
}

impl SessionHandle {
    /// Deletes aged blobs that no `blobs` row registers, checking up to `max_lookups`
    /// aged digests after `after` in digest order. Runs in the actor loop under the
    /// actor's own blob store, so no commit interleaves and a concurrent put of the same
    /// content keeps its blob. Every unchecked blob is kept.
    ///
    /// The actor answers no other control message meanwhile; each store read and the
    /// listing and the removal are bounded by `store_op_deadline`.
    ///
    /// # Errors
    ///
    /// `Busy`, `Unavailable`, `Timeout`, store read failures and `Blob` when listing or
    /// removing failed; blobs removed before a failure stay removed. Dropping the
    /// future stops only the wait.
    pub async fn collect_blobs(
        &self,
        request: CollectBlobsRequest,
    ) -> Result<BlobsCollected, Error> {
        let (reply, answer) = oneshot::channel();
        send(
            &self.inner.control,
            Control::CollectBlobs(request, reply),
            Inbox::Control,
        )?;
        receive(answer).await
    }
}
