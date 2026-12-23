//! The supervised task that ends process trees whose owners went away.
use crate::prelude::*;

use std::{
    convert::Infallible,
    num::NonZeroUsize,
    time::{Duration, Instant},
};

use observe_base::tracing::{debug, warn};
use process_tree_base::TreeReaper;
use runtime_base::TaskOwner;

/// Killing and reaping what is left once every session actor has stopped.
const DRAIN_DEADLINE: Duration = Duration::from_secs(10);

/// Owns the reaper worker shared by the command executor and the script tool.
#[derive(Debug)]
pub(crate) struct Reaper {
    handle: TreeReaper,
    owner: TaskOwner,
}

impl Reaper {
    /// Starts the worker.
    ///
    /// # Errors
    ///
    /// `Runtime` when the task cannot be started.
    pub(crate) fn start() -> Result<Self, Error> {
        let (handle, worker) = TreeReaper::new();
        let mut owner = TaskOwner::new("process-reaper", NonZeroUsize::MIN);
        owner
            .spawn("tree-reaper", move |token| async move {
                worker.run(token.cancelled_owned()).await;
                Ok::<_, Infallible>(())
            })
            .map_err(|error| master_err!(Runtime, "process reaper not started", error))?;
        Ok(Self { handle, owner })
    }

    pub(crate) fn handle(&self) -> TreeReaper {
        self.handle.clone()
    }

    /// Resolves only if the worker ends by itself: closures could no longer be confirmed.
    pub(crate) async fn failed(&mut self) -> Error {
        match self.owner.join_next().await {
            Some(Err(error)) => master_err!(Runtime, "process reaper failed", error),
            Some(Ok(_)) | None => master_err!(Runtime, "process reaper ended early"),
        }
    }

    /// Ends the remaining trees and joins the worker; call it after the runtime stopped.
    ///
    /// # Errors
    ///
    /// `Runtime` when a tree was still alive at the deadline; dropping it kills it unconfirmed.
    pub(crate) async fn stop(mut self) -> Result<(), Error> {
        let report = self.owner.shutdown(Instant::now() + DRAIN_DEADLINE).await;
        if !report.is_clean() {
            warn!("process reaper did not drain");
        }
        report
            .into_result()
            .map_err(|error| master_err!(Runtime, "processes did not stop cleanly", error))?;
        debug!("process reaper stopped");
        Ok(())
    }
}
