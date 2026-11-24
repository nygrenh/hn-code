//! Blob garbage collection (S3-3 §7.4): deletes aged session blobs that no `blobs` row
//! registers. Each pass visits at most `blob_gc_sessions_per_pass` sessions and checks at
//! most `blob_gc_lookups_per_pass` digests; the next pass continues where it stopped.
use crate::prelude::*;

use std::collections::HashSet;

use blobs::GcRequest;
use catalog::{PageLimit, SessionAvailability, SessionIndexEntry, SessionLifecycle};
use id_base::SessionId;
use integrity_base::BlobDigest;
use observe_base::tracing::{debug, warn};
use session::OpenMode;
use tokio::time::timeout;

use crate::{data_dir::session_db, error::session_call, shared::Shared, startup::now};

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

/// One session's outcome.
struct Collected {
    lookups: usize,
    removed: usize,
    /// The last digest checked when aged digests remain unchecked.
    stopped_at: Option<BlobDigest>,
}

impl BlobGc {
    /// Collects the next sessions' garbage. A session that fails is logged and skipped.
    ///
    /// # Errors
    ///
    /// `Catalog` or `Timeout` when the session scan fails; the cursor stays put.
    pub(crate) async fn pass(&mut self, shared: &Shared) -> Result<PassReport, Error> {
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
                self.visit(shared, &entry, Some(from), &mut budget, &mut report)
                    .await;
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
            self.visit(shared, entry, None, &mut budget, &mut report)
                .await;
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

    async fn visit(
        &mut self,
        shared: &Shared,
        entry: &SessionIndexEntry,
        from: Option<BlobDigest>,
        budget: &mut usize,
        report: &mut PassReport,
    ) {
        let session_id = entry.parts().session_id;
        report.sessions += 1;
        match collect(shared, session_id, from, *budget).await {
            Ok(collected) => {
                *budget = budget.saturating_sub(collected.lookups);
                report.lookups += collected.lookups;
                report.removed += collected.removed;
                self.resume = collected.stopped_at.map(|digest| (session_id, digest));
            }
            Err(error) => {
                warn!(session = %session_id, error = %error, "session blobs not collected");
            }
        }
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

/// Checks up to `budget` aged digests after `from` in digest order and collects the
/// unregistered ones; every unchecked blob is kept.
async fn collect(
    shared: &Shared,
    session_id: SessionId,
    from: Option<BlobDigest>,
    budget: usize,
) -> Result<Collected, Error> {
    let deadline = shared.deadline();
    let grace = shared.config.parts().blob_gc_grace;
    let dir = shared.dir.session_dir(session_id);
    let blobs = &shared.ports.blobs;
    let entries = timeout(deadline, blobs.list(&dir))
        .await
        .map_err(|_elapsed| Error::timeout())??;
    let at = now()?;
    let cutoff = at
        .checked_sub(grace)
        .map_or(i64::MIN, |cutoff| cutoff.unix_millis());
    let mut aged: Vec<BlobDigest> = entries
        .iter()
        .filter(|entry| entry.modified().unix_millis() <= cutoff)
        .map(|entry| entry.info().digest())
        .filter(|digest| from.is_none_or(|from| *digest > from))
        .collect();
    aged.sort_unstable();
    let stopped_at = (aged.len() > budget)
        .then(|| aged.get(budget.saturating_sub(1)).copied())
        .flatten();
    aged.truncate(budget);
    let mut collected = Collected {
        lookups: aged.len(),
        removed: 0,
        stopped_at,
    };
    if aged.is_empty() {
        return Ok(collected);
    }
    let db = session_call(
        deadline,
        shared
            .ports
            .session_store
            .open(&session_db(&dir), OpenMode::ReadOnly),
        "session not opened",
    )
    .await?;
    let mut keep: HashSet<BlobDigest> = entries.iter().map(|entry| entry.info().digest()).collect();
    let mut unregistered = 0_usize;
    for digest in &aged {
        if session_call(deadline, db.blob(*digest), "blob row not read")
            .await?
            .is_none()
        {
            keep.remove(digest);
            unregistered += 1;
        }
    }
    drop(db);
    if unregistered > 0 {
        let report = timeout(
            deadline,
            blobs.collect_garbage(&dir, GcRequest::new(keep, grace, at)),
        )
        .await
        .map_err(|_elapsed| Error::timeout())??;
        collected.removed = report.removed().len();
    }
    Ok(collected)
}
