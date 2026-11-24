//! Blob garbage collection (S3-3 §7.4): asks each running session actor to delete its
//! aged blobs that no `blobs` row registers. Each pass visits at most
//! `blob_gc_sessions_per_pass` sessions and checks at most `blob_gc_lookups_per_pass`
//! digests; the next pass continues where it stopped.
//!
//! Only sessions whose actor already runs are collected: the janitor opens no actor, as
//! for its other work, and the actor is the only safe place to delete, since it owns the
//! puts and commits. A session that stays closed keeps its orphans until it is open
//! during a pass.
use crate::prelude::*;

use catalog::{PageLimit, SessionAvailability, SessionIndexEntry, SessionLifecycle};
use id_base::SessionId;
use integrity_base::BlobDigest;
use observe_base::tracing::{debug, warn};
use session_runtime::{BlobsCollected, CollectBlobsRequest};
use tokio::time::timeout;

use crate::{shared::Shared, supervisor::Supervisor};

/// Where the next pass starts.
#[derive(Debug, Default)]
pub(crate) struct BlobGc {
    /// The scan continues after this session id, or from the first one.
    after: Option<SessionId>,
    /// A session whose digests were checked only up to this one.
    resume: Option<(SessionId, BlobDigest)>,
}

/// What one pass did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PassReport {
    pub(crate) sessions: usize,
    pub(crate) lookups: usize,
    pub(crate) removed: usize,
}

impl BlobGc {
    /// Collects the next sessions' garbage. A session that fails is logged and skipped.
    ///
    /// # Errors
    ///
    /// `Catalog` or `Timeout` when the session scan fails, `ShuttingDown` or `Busy` when
    /// the supervisor does not answer; the cursor stays put.
    pub(crate) async fn pass(
        &mut self,
        shared: &Shared,
        supervisor: &Supervisor,
    ) -> Result<PassReport, Error> {
        let parts = shared.config.parts();
        let mut sessions_left = parts.blob_gc_sessions_per_pass;
        let mut budget = parts.blob_gc_lookups_per_pass;
        let mut report = PassReport::default();
        if let Some((session_id, from)) = self.resume.take() {
            sessions_left -= 1;
            let read = shared
                .call(
                    shared.store().get_session(session_id),
                    "session read failed",
                )
                .await;
            let entry = match read {
                Ok(entry) => Some(entry),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::Catalog {
                            kind: catalog::ErrorKind::NotFound { .. }
                        }
                    ) =>
                {
                    None
                }
                Err(error) => return Err(error),
            };
            if let Some(entry) = entry.filter(collectable) {
                self.visit(
                    shared,
                    supervisor,
                    &entry,
                    Some(from),
                    &mut budget,
                    &mut report,
                )
                .await?;
                if self.resume.is_some() || budget == 0 || sessions_left == 0 {
                    return Ok(finish(report));
                }
            }
        }
        let wanted = u16::try_from(sessions_left)
            .unwrap_or(u16::MAX)
            .min(PageLimit::MAX);
        let Ok(limit) = PageLimit::try_from(wanted) else {
            return Ok(finish(report));
        };
        let page = shared
            .call(
                shared.store().scan_sessions(self.after, limit),
                "sessions not scanned",
            )
            .await?;
        let mut stopped = false;
        for entry in &page.items {
            self.after = Some(entry.parts().session_id);
            if !collectable(entry) {
                continue;
            }
            self.visit(shared, supervisor, entry, None, &mut budget, &mut report)
                .await?;
            if self.resume.is_some() || budget == 0 {
                stopped = true;
                break;
            }
        }
        let rest_of_page =
            stopped && self.after != page.items.last().map(|entry| entry.parts().session_id);
        if page.next.is_none() && !rest_of_page {
            self.after = None;
        }
        Ok(finish(report))
    }

    /// Collects one session if its actor runs; a failed collection is logged.
    async fn visit(
        &mut self,
        shared: &Shared,
        supervisor: &Supervisor,
        entry: &SessionIndexEntry,
        from: Option<BlobDigest>,
        budget: &mut usize,
        report: &mut PassReport,
    ) -> Result<(), Error> {
        let session_id = entry.parts().session_id;
        let Some(handle) = supervisor.peek(session_id).await? else {
            return Ok(());
        };
        report.sessions += 1;
        let request = CollectBlobsRequest {
            after: from,
            max_lookups: *budget,
            grace: shared.config.parts().blob_gc_grace,
        };
        // The actor bounds each step; this bounds only the wait for its answer.
        let collected = timeout(shared.deadline(), handle.collect_blobs(request))
            .await
            .map_err(|_elapsed| Error::timeout())
            .and_then(|done| done.map_err(|source| Error::session(source, "blobs not collected")));
        match collected {
            Ok(BlobsCollected {
                lookups,
                removed,
                stopped_at,
            }) => {
                *budget = budget.saturating_sub(lookups);
                report.lookups += lookups;
                report.removed += removed;
                self.resume = stopped_at.map(|digest| (session_id, digest));
            }
            Err(error) => {
                warn!(session = %session_id, error = %error, "session blobs not collected");
            }
        }
        Ok(())
    }
}

fn finish(report: PassReport) -> PassReport {
    if report.removed > 0 {
        debug!(removed = report.removed, "unreferenced blobs removed");
    }
    report
}

/// Only settled sessions with usable files: creates and deletes own their directories.
fn collectable(entry: &SessionIndexEntry) -> bool {
    let parts = entry.parts();
    matches!(
        parts.lifecycle,
        SessionLifecycle::Active | SessionLifecycle::Archived(_)
    ) && parts.availability == SessionAvailability::Ok
}
