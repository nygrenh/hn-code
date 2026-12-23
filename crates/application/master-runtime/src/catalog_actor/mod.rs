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

#[derive(Debug)]
enum Message {
    Apply(Box<session_runtime::IndexUpdate>, oneshot::Sender<()>),
    /// Drops a deleted session's attention state.
    Forget(SessionId),
    /// How many sessions have attention state, for tests.
    #[cfg(test)]
    Tracked(oneshot::Sender<usize>),
}

/// Sends index updates to the catalog actor. Cheap to clone.
#[derive(Clone, Debug)]
pub(crate) struct CatalogHandle {
    tx: mpsc::Sender<Message>,
}

impl CatalogHandle {
    /// Applies one update and waits until it is committed or dropped.
    ///
    /// Returns once the catalog is gone too, so a pump never blocks shutdown.
    pub(crate) async fn apply(&self, update: session_runtime::IndexUpdate) {
        let (done, applied) = oneshot::channel();
        if self
            .tx
            .send(Message::Apply(Box::new(update), done))
            .await
            .is_ok()
        {
            let _gone = applied.await;
        }
    }

    /// Drops the attention state of a deleted session, after updates queued before it.
    pub(crate) async fn forget(&self, session_id: SessionId) {
        let _gone = self.tx.send(Message::Forget(session_id)).await;
    }

    /// How many sessions the actor keeps attention state for.
    #[cfg(test)]
    pub(crate) async fn tracked(&self) -> Option<usize> {
        let (reply, answer) = oneshot::channel();
        self.tx.send(Message::Tracked(reply)).await.ok()?;
        answer.await.ok()
    }
}

/// The actor task's state.
pub(crate) struct CatalogActor {
    shared: Arc<Shared>,
    rx: mpsc::Receiver<Message>,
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
                    Some(message) => self.handle(message).await,
                    None => return Ok(()),
                },
            }
        }
        self.rx.close();
        while let Some(message) = self.rx.recv().await {
            self.handle(message).await;
        }
        Ok(())
    }

    async fn handle(&mut self, message: Message) {
        match message {
            Message::Apply(update, done) => {
                let session_id = update.session_id;
                if let Err(error) = self.apply(*update).await {
                    warn!(session = %session_id, error = %error, "index update not applied");
                }
                let _gone = done.send(());
            }
            Message::Forget(session_id) => {
                self.seen.remove(&session_id);
            }
            #[cfg(test)]
            Message::Tracked(reply) => {
                let _gone = reply.send(self.seen.len());
            }
        }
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
            update.oldest_pending.as_ref(),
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
