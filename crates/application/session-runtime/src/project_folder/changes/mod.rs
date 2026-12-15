//! What one turn changed in the project folder, measured from before its first write.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fmt, io, sync::Arc, time::Duration};

use folder::{ChangeTracker, Changes, OperationControl, Snapshot, TrackRequest};
use observe_base::tracing::warn;
use runtime_base::{BlockingPool, CancellationToken};
use tokio::sync::OnceCell;

use crate::ProjectWorkspace;

/// Tracks one turn. A failure is logged and leaves the turn without a change record.
pub(crate) struct ChangeRecorder {
    tracker: Arc<dyn ChangeTracker>,
    request: TrackRequest,
    blocking: BlockingPool,
    deadline: Duration,
    /// Set at the first write; `None` inside when the snapshot failed.
    before: OnceCell<Option<Snapshot>>,
}

impl ChangeRecorder {
    pub(crate) fn new(
        tracker: Arc<dyn ChangeTracker>,
        project: &ProjectWorkspace,
        blocking: BlockingPool,
        deadline: Duration,
    ) -> Self {
        let request = TrackRequest::new(project.folder.clone(), project.tracking_dir.clone())
            .excluding(project.data_dir.clone());
        Self {
            tracker,
            request,
            blocking,
            deadline,
            before: OnceCell::new(),
        }
    }

    /// Records the folder before the turn's first write; later calls do nothing.
    pub(crate) async fn before_write(&self, cancel: &CancellationToken) {
        self.before
            .get_or_init(|| async {
                // A crashed or aborted turn may have left its snapshot behind.
                self.clear().await;
                let control = self.control(cancel.child())?;
                self.tracker
                    .snapshot(&self.request, &control)
                    .await
                    .map_err(|error| warn!(%error, "folder snapshot failed"))
                    .ok()
            })
            .await;
    }

    /// The files changed since the first write, then removes the snapshot.
    pub(crate) async fn finish(&self) -> Option<Changes> {
        let before = self.before.get()?;
        let changes = match before {
            Some(before) => self.compare(before).await,
            None => None,
        };
        self.clear().await;
        changes.filter(|changes| !changes.files.is_empty())
    }

    async fn compare(&self, before: &Snapshot) -> Option<Changes> {
        // A stopped turn still records what it wrote.
        let control = self.control(CancellationToken::new())?;
        self.tracker
            .changes(&self.request, before, &control)
            .await
            .map_err(|error| warn!(%error, "folder comparison failed"))
            .ok()
    }

    fn control(&self, cancel: CancellationToken) -> Option<OperationControl> {
        OperationControl::with_timeout(self.deadline, cancel)
            .map_err(|error| warn!(%error, "folder tracking has no deadline"))
            .ok()
    }

    /// Removes the tracker's own directory.
    async fn clear(&self) {
        let directory = self.request.scratch().to_path_buf();
        let removed = self
            .blocking
            .run("change-tracking-cleanup", move || {
                std::fs::remove_dir_all(directory)
            })
            .await;
        match removed {
            Ok(Err(error)) if error.kind() != io::ErrorKind::NotFound => {
                warn!(%error, "folder snapshot not removed");
            }
            Err(error) => warn!(%error, "folder snapshot not removed"),
            Ok(_) => {}
        }
    }
}

impl fmt::Debug for ChangeRecorder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChangeRecorder")
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}
