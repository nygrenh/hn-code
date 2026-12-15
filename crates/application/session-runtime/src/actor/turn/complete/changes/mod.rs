//! Stores a turn's folder changes as the patch blob and summary `TurnFinished` carries.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_records::{BoundedText, BoundedVec, DiffFile, DiffSummary, FileChange};
use folder::{ChangeKind, ChangedFile, Changes};
use observe_base::tracing::warn;
use session::re_exports::MediaType;

use crate::{actor::SessionActor, ports::TEXT_MEDIA_TYPE};

/// Files a summary lists; the totals cover all of them.
const MAX_LISTED_FILES: usize = 32;

impl SessionActor {
    /// Best effort: a failure here must not keep the turn from completing.
    pub(super) async fn diff_summary(&self, changes: Changes) -> Option<DiffSummary> {
        let files_total = u32::try_from(changes.files.len()).unwrap_or(u32::MAX);
        let total = |lines: fn(&ChangedFile) -> u32| {
            changes.files.iter().map(lines).fold(0, u32::saturating_add)
        };
        let insertions = total(|file| file.insertions);
        let deletions = total(|file| file.deletions);
        let files = changes.files.iter().take(MAX_LISTED_FILES).map(listed);
        let files = BoundedVec::new(files.collect())
            .map_err(|error| warn!(%error, "change summary is too long"))
            .ok()?;
        let media_type = MediaType::new(TEXT_MEDIA_TYPE)
            .map_err(|error| warn!(%error, "invalid media type"))
            .ok()?;
        let blob = self
            .ports
            .blobs
            .put(media_type, changes.patch)
            .await
            .map_err(|error| warn!(%error, "turn patch not stored"))
            .ok()?;
        Some(DiffSummary {
            blob,
            files,
            files_total,
            insertions,
            deletions,
        })
    }
}

fn listed(file: &ChangedFile) -> DiffFile {
    DiffFile {
        path: BoundedText::truncated(&file.path),
        change: match file.change {
            ChangeKind::Added => FileChange::Added,
            ChangeKind::Modified => FileChange::Modified,
            ChangeKind::Deleted => FileChange::Deleted,
        },
        insertions: file.insertions,
        deletions: file.deletions,
    }
}
