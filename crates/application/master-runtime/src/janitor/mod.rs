//! The janitor task: purges `trash/` (S3-3 §8.3) and prunes catalog tombstones (§2.3).
use crate::prelude::*;

use std::{fs, path::PathBuf, sync::Arc};

use catalog::TombstoneRetention;
use observe_base::tracing::{debug, warn};
use runtime_base::CancellationToken;
use tokio::time::{MissedTickBehavior, interval};

use crate::{data_dir::remove_tree, shared::Shared, startup::now};

/// Ticks every `janitor_interval`, the first at start, until `token` is cancelled.
/// A failed tick is logged and retried at the next one.
pub(crate) async fn run(shared: Arc<Shared>, token: CancellationToken) -> Result<(), Error> {
    let mut ticks = interval(shared.config.parts().janitor_interval);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            () = token.cancelled() => return Ok(()),
            _ = ticks.tick() => {
                if let Err(error) = tick(&shared).await {
                    warn!(error = %error, "janitor tick failed");
                }
            }
        }
    }
}

/// Removes up to `trash_purge_per_tick` trash entries, then prunes tombstones.
pub(crate) async fn tick(shared: &Shared) -> Result<usize, Error> {
    let trash = shared.dir.trash_dir();
    let bound = shared.config.parts().trash_purge_per_tick;
    let purged = shared
        .blocking("purge-trash", move || purge(&trash, bound))
        .await?;
    if purged > 0 {
        debug!(purged, "trash entries removed");
    }
    shared
        .call(
            shared
                .store()
                .prune_tombstones(TombstoneRetention::at(now()?)),
            "tombstones not pruned",
        )
        .await?;
    Ok(purged)
}

fn purge(trash: &std::path::Path, bound: usize) -> Result<usize, Error> {
    let entries: Vec<PathBuf> = fs::read_dir(trash)
        .map_err(|source| Error::io(source, "trash directory unreadable"))?
        .take(bound)
        .map(|entry| {
            entry
                .map(|entry| entry.path())
                .map_err(|source| Error::io(source, "trash directory unreadable"))
        })
        .collect::<Result<_, _>>()?;
    for path in &entries {
        remove_tree(path)?;
    }
    Ok(entries.len())
}
