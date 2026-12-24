//! The janitor task: purges `trash/` (S3-3 §8.3), prunes catalog tombstones (§2.3) and
//! collects unreferenced session blobs (§7.4).
use crate::prelude::*;

use std::{fs, future::Future, path::Path, sync::Arc};

use catalog::{TombstoneFloor, TombstoneRetention};
use observe_base::tracing::{debug, warn};
use runtime_base::CancellationToken;
use tokio::time::{MissedTickBehavior, interval};

use crate::{
    data_dir::remove_tree, feeds::Feeds, shared::Shared, startup::now, supervisor::Supervisor,
};

pub(crate) use blob_gc::BlobGc;
#[cfg(test)]
pub(crate) use blob_gc::PassReport;

mod blob_gc;

/// Ticks every `janitor_interval` and collects blobs every `blob_gc_interval`, both
/// first at start, until `token` is cancelled. A failed step is logged and retried at
/// its next tick; a cancelled step stops where it is, which every step tolerates.
pub(crate) async fn run(
    shared: Arc<Shared>,
    supervisor: Supervisor,
    token: CancellationToken,
) -> Result<(), Error> {
    let parts = shared.config.parts();
    let mut ticks = interval(parts.janitor_interval);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut collections = interval(parts.blob_gc_interval);
    collections.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut gc = BlobGc::default();
    loop {
        tokio::select! {
            biased;
            () = token.cancelled() => return Ok(()),
            _ = ticks.tick() => {
                if let Some(Err(error)) = until_cancelled(&token, tick(&shared)).await {
                    warn!(error = %error, "janitor tick failed");
                }
            }
            _ = collections.tick() => {
                if let Some(Err(error)) = until_cancelled(&token, gc.pass(&shared, &supervisor)).await {
                    warn!(error = %error, "blob collection failed");
                }
            }
        }
    }
}

/// Runs `step` unless `token` is cancelled first; `None` when it was.
async fn until_cancelled<T>(token: &CancellationToken, step: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        () = token.cancelled() => None,
        done = step => Some(done),
    }
}

/// Removes up to `trash_purge_per_tick` trash entries, then prunes tombstones and wakes
/// feed readers when the floor moved.
pub(crate) async fn tick(shared: &Shared) -> Result<usize, Error> {
    let trash = shared.dir.trash_dir();
    let bound = shared.config.parts().trash_purge_per_tick;
    let purged = shared
        .blocking("purge-trash", move || purge(&trash, bound))
        .await?;
    if purged > 0 {
        debug!(purged, "trash entries removed");
    }
    let before = shared
        .call(shared.store().feed_position(), "feed position not read")
        .await?
        .floor();
    let after = shared
        .call(
            shared
                .store()
                .prune_tombstones(TombstoneRetention::at(now()?)),
            "tombstones not pruned",
        )
        .await?;
    wake_if_moved(&shared.feeds, before, after);
    Ok(purged)
}

/// Wakes feed readers when pruning raised the floor, so a cursor below it resnapshots.
pub(crate) fn wake_if_moved(feeds: &Feeds, before: TombstoneFloor, after: TombstoneFloor) -> bool {
    let moved = after != before;
    if moved {
        feeds.bump();
    }
    moved
}

/// Removes up to `bound` entries. One that fails is logged, passed over and tried again at
/// the next tick, so it holds up no other.
fn purge(trash: &Path, bound: usize) -> Result<usize, Error> {
    let entries =
        fs::read_dir(trash).map_err(|source| Error::io(source, "trash directory unreadable"))?;
    let mut removed = 0;
    for entry in entries {
        if removed == bound {
            break;
        }
        let entry = entry.map_err(|source| Error::io(source, "trash directory unreadable"))?;
        match remove_tree(&entry.path()) {
            Ok(()) => removed += 1,
            Err(error) => {
                let entry = entry.file_name();
                warn!(entry = %entry.display(), error = %error, "trash entry not removed");
            }
        }
    }
    Ok(removed)
}
