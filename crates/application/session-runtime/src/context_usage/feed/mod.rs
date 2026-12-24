//! The live value: one owned task measures the newest target and keeps only the latest result.
use crate::prelude::*;

use std::{convert::Infallible, num::NonZeroUsize, sync::Arc, time::Duration};

use observe_base::tracing::warn;
use runtime_base::{CancellationToken, TaskOwner};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

use super::{ContextMeter, ContextUsageView, UsageTarget};

/// Turns measurement requests into a watched value.
pub(crate) struct UsageFeed {
    meter: Arc<ContextMeter>,
    /// The least time between two values.
    interval: Duration,
    targets: watch::Sender<Option<UsageTarget>>,
    values: watch::Sender<Option<ContextUsageView>>,
    owner: TaskOwner,
}

impl UsageFeed {
    pub(crate) fn new(meter: ContextMeter, interval: Duration, parent: &CancellationToken) -> Self {
        Self {
            meter: Arc::new(meter),
            interval,
            targets: watch::Sender::new(None),
            values: watch::Sender::new(None),
            owner: TaskOwner::with_parent("session-usage", NonZeroUsize::MIN, parent),
        }
    }

    pub(crate) fn meter(&self) -> Arc<ContextMeter> {
        Arc::clone(&self.meter)
    }

    /// Whether anyone would see a value.
    pub(crate) fn is_watched(&self) -> bool {
        self.values.receiver_count() > 0
    }

    /// Watches the value. The first watcher starts with none, because what was measured
    /// before it came may be outdated.
    pub(crate) fn watch(&self) -> watch::Receiver<Option<ContextUsageView>> {
        if !self.is_watched() {
            self.values.send_replace(None);
        }
        self.values.subscribe()
    }

    /// Measures `target` next. It replaces a request that still waits, and does nothing
    /// without a watcher or after [`Self::shutdown`].
    pub(crate) fn request(&mut self, target: UsageTarget) -> Result<(), Error> {
        if !self.is_watched() || self.owner.token().is_cancelled() {
            return Ok(());
        }
        self.targets.send_replace(Some(target));
        if !self.owner.is_empty() {
            return Ok(());
        }
        let worker = Worker {
            meter: Arc::clone(&self.meter),
            interval: self.interval,
            targets: self.targets.subscribe(),
            values: self.values.clone(),
        };
        self.owner
            .spawn("usage", move |cancel| async move {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => {}
                    () = worker.run() => {}
                }
                Ok::<(), Infallible>(())
            })
            .map_err(|source| session_runtime_err!(Internal, "usage task not started", source))
    }

    /// Stops the task and joins it; a measurement only reads, so nothing is lost.
    pub(crate) async fn shutdown(&mut self) {
        let _joined = self.owner.shutdown(Instant::now().into_std()).await;
    }
}

struct Worker {
    meter: Arc<ContextMeter>,
    interval: Duration,
    targets: watch::Receiver<Option<UsageTarget>>,
    values: watch::Sender<Option<ContextUsageView>>,
}

impl Worker {
    async fn run(mut self) {
        // The request that started the task counts as new.
        self.targets.mark_changed();
        while self.targets.changed().await.is_ok() {
            let target = self.targets.borrow_and_update().clone();
            let Some(target) = target.filter(|_| self.values.receiver_count() > 0) else {
                continue;
            };
            match self.meter.measure(target).await {
                Ok(value) => {
                    self.values.send_if_modified(|current| {
                        let changed = *current != value;
                        *current = value;
                        changed
                    });
                }
                // The last value stays, and its leaf and root say what it is about.
                Err(error) => warn!(error = %error, "context usage not measured"),
            }
            sleep(self.interval).await;
        }
    }
}
