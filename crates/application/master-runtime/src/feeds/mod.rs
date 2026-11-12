//! Change notification for the session-list and attention feeds (S3-3 §2.3).
use crate::prelude::*;

use tokio::sync::watch;

/// Signals catalog commits that may have moved a feed.
#[derive(Clone, Debug)]
pub(crate) struct Feeds(watch::Sender<u64>);

impl Feeds {
    pub(crate) fn new() -> Self {
        Self(watch::Sender::new(0))
    }

    /// Announces a commit that took a `change_seq`.
    pub(crate) fn bump(&self) {
        self.0
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    pub(crate) fn watch(&self) -> FeedWatch {
        FeedWatch(self.0.subscribe())
    }
}

/// Wakes a feed reader after catalog commits. Cheap to clone.
///
/// A wake-up carries no data: the reader reads its feed from its own cursor with
/// [`MasterRuntime::session_list_since`](crate::MasterRuntime::session_list_since) or
/// [`MasterRuntime::attention_since`](crate::MasterRuntime::attention_since). Wake-ups
/// coalesce, so a slow reader never falls behind the notifier.
#[derive(Clone, Debug)]
pub struct FeedWatch(watch::Receiver<u64>);

impl FeedWatch {
    /// Waits for a commit after the last one seen here.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::ShuttingDown`] once the runtime is gone.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe; no deadline, select against the caller's own.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn changed(&mut self) -> Result<(), Error> {
        self.0
            .changed()
            .await
            .map_err(|_closed| Error::shutting_down())
    }
}
