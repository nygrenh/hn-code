//! The catalog actor: applies session index updates under the `summary_version` guard and
//! derives attention transitions (S3-3 §8.6).
use crate::prelude::*;

use std::{collections::HashMap, sync::Arc};

use catalog::{IndexUpdate, IndexUpdateOutcome};
use id_base::SessionId;
use observe_base::tracing::{debug, warn};
use runtime_base::CancellationToken;
use time_base::Timestamp;
use tokio::sync::{mpsc, oneshot};

use crate::{
    attention::{self, Seen},
    convert,
    shared::Shared,
};

/// Bound of the catalog inbox; pumps wait for room, which coalesces their updates.
const INBOX: usize = 256;

/// Sends index updates to the catalog actor. Cheap to clone.
#[derive(Clone, Debug)]
pub(crate) struct CatalogHandle {
    tx: mpsc::Sender<(session_runtime::IndexUpdate, oneshot::Sender<()>)>,
}

impl CatalogHandle {
    /// Applies one update and waits until it is committed or dropped.
    ///
    /// Returns once the catalog is gone too, so a pump never blocks shutdown.
    pub(crate) async fn apply(&self, update: session_runtime::IndexUpdate) {
        let (done, applied) = oneshot::channel();
        if self.tx.send((update, done)).await.is_ok() {
            let _gone = applied.await;
        }
    }
}

/// The actor task's state.
pub(crate) struct CatalogActor {
    shared: Arc<Shared>,
    rx: mpsc::Receiver<(session_runtime::IndexUpdate, oneshot::Sender<()>)>,
    seen: HashMap<SessionId, Seen>,
}

impl CatalogActor {
    pub(crate) fn new(shared: Arc<Shared>) -> (Self, CatalogHandle) {
        let (tx, rx) = mpsc::channel(INBOX);
        let actor = Self {
            shared,
            rx,
            seen: HashMap::new(),
        };
        (actor, CatalogHandle { tx })
    }

    /// Applies updates until every handle is dropped or `token` is cancelled; queued
    /// updates are applied before it returns.
    pub(crate) async fn run(mut self, token: CancellationToken) -> Result<(), Error> {
        loop {
            tokio::select! {
                biased;
                () = token.cancelled() => break,
                next = self.rx.recv() => match next {
                    Some((update, done)) => self.handle(update, done).await,
                    None => return Ok(()),
                },
            }
        }
        self.rx.close();
        while let Some((update, done)) = self.rx.recv().await {
            self.handle(update, done).await;
        }
        Ok(())
    }

    async fn handle(&mut self, update: session_runtime::IndexUpdate, done: oneshot::Sender<()>) {
        let session_id = update.session_id;
        if let Err(error) = self.apply(update).await {
            warn!(session = %session_id, error = %error, "index update not applied");
        }
        let _gone = done.send(());
    }

    async fn apply(&mut self, update: session_runtime::IndexUpdate) -> Result<(), Error> {
        let session_id = update.session_id;
        let summary = convert::summary(&update.summary)?;
        let seen = match self.seen.get(&session_id) {
            Some(seen) => *seen,
            None => {
                let shared = Arc::clone(&self.shared);
                let entry = shared
                    .call(
                        shared.store().get_session(session_id),
                        "index row read failed",
                    )
                    .await?;
                Seen::of(&entry)
            }
        };
        let at = Timestamp::now()
            .map_err(|source| master_runtime_err!(Internal, "clock unavailable", source))?;
        let transition = attention::transition(
            seen,
            summary.status,
            update.last_turn.as_ref(),
            update.last_approval.as_ref(),
            at,
        )?;
        let update = IndexUpdate::new(session_id, summary, transition.change, transition.resolved)
            .map_err(|source| Error::catalog(source, "invalid index update"))?;
        let shared = Arc::clone(&self.shared);
        let outcome = shared
            .call(
                shared.store().apply_index_update(update),
                "index update failed",
            )
            .await?;
        match outcome {
            IndexUpdateOutcome::Applied(_) => {
                self.seen.insert(session_id, transition.seen);
                self.shared.feeds.bump();
            }
            IndexUpdateOutcome::Dropped(reason) => {
                debug!(session = %session_id, ?reason, "index update dropped");
            }
        }
        Ok(())
    }
}
