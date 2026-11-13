//! The session actor: one supervised task, the single writer of its database.
use crate::prelude::*;

use std::{fmt, future::Future, sync::Arc, time::Duration};

use event_records::EventBody;
use runtime_base::CancellationToken;
use session::{
    CommitReceipt, Lease, PlannedCommit, Session, SessionCommit, SessionDb, SessionKey,
    re_exports::Timestamp,
};
use tokio::{sync::mpsc, time::timeout};

use crate::{
    ActorConfig, SessionPorts, TurnEndNotice,
    handle::{Control, Work},
    ids::OsIds,
    live::Live,
    port::ChildMessage,
    publish::Publisher,
};

use turn::{Admission, TurnChild};

mod close;
mod control;
mod facts;
mod open;
mod run;
mod turn;
mod work;

/// Fault hooks for in-crate tests; production actors never set them.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Faults {
    /// The turn child ignores its cancellation once the engine returned.
    pub(crate) hang_after_turn: bool,
}

/// One session's actor. Built by [`SessionActor::open`], driven by [`SessionActor::run`].
pub struct SessionActor {
    key: SessionKey,
    config: ActorConfig,
    ports: SessionPorts,
    db: Arc<dyn SessionDb>,
    lease: Lease,
    session: Session,
    publisher: Publisher,
    live: Arc<Live>,
    control: mpsc::Receiver<Control>,
    work: mpsc::Receiver<Work>,
    child_tx: mpsc::Sender<ChildMessage>,
    child_rx: mpsc::Receiver<ChildMessage>,
    token: CancellationToken,
    turn: Option<TurnChild>,
    admission: Option<Admission>,
    accepting: bool,
    ids: OsIds,
    #[cfg(test)]
    faults: Faults,
}

impl fmt::Debug for SessionActor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionActor")
            .field("session_id", &self.key.session_id)
            .field("fence", &self.lease.fence())
            .field("turn", &self.turn.is_some())
            .finish_non_exhaustive()
    }
}

/// Bounds one session-store operation and translates its result into actor errors.
///
/// Store operations are cancel-safe at the actor boundary: a timeout or cancellation drops
/// the future and leaves the caller to apply the operation's documented atomicity contract.
pub(crate) async fn bounded_store<T>(
    deadline: Duration,
    operation: impl Future<Output = Result<T, session::Error>>,
    message: &'static str,
) -> Result<T, Error> {
    timeout(deadline, operation)
        .await
        .map_err(|_elapsed| Error::timeout())?
        .map_err(|source| Error::session(source, message))
}

impl SessionActor {
    /// Commits a planned transaction, then adopts its state and publishes it.
    ///
    /// In-memory state changes only after `COMMIT` returned (S3-1 §5.3).
    async fn commit(&mut self, planned: PlannedCommit) -> Result<CommitReceipt, Error> {
        let (commit, next) = planned.into_parts();
        let ends = turn_ends(&commit);
        let receipt = bounded_store(
            self.config.parts().store_op_deadline,
            self.db.commit(&self.lease, commit),
            "session commit failed",
        )
        .await?;
        self.session = next;
        let tree = self.session.state().tree();
        let last = ends.into_iter().rev().find_map(|(turn_id, end)| {
            tree.turn(turn_id).map(|turn| TurnEndNotice {
                turn_id,
                item_id: turn.item_id,
                end,
            })
        });
        if let Some(summary) = self.session.summary() {
            self.publisher.committed(summary, last);
        }
        Ok(receipt)
    }

    /// Bounds a store read by `store_op_deadline`.
    async fn read<T>(
        &self,
        read: impl Future<Output = Result<T, session::Error>>,
        message: &'static str,
    ) -> Result<T, Error> {
        bounded_store(self.config.parts().store_op_deadline, read, message).await
    }
}

/// The ends of turns a commit writes.
fn turn_ends(commit: &SessionCommit) -> Vec<(session::re_exports::TurnId, session::TurnEnd)> {
    commit
        .events()
        .iter()
        .filter_map(|event| match event.record.record().decode_body() {
            Ok(EventBody::TurnFinished(body)) => session::TurnFinished::try_from(*body).ok(),
            _ => None,
        })
        .map(|finished| (finished.turn_id, finished.end))
        .collect()
}

pub(crate) fn now() -> Result<Timestamp, Error> {
    Timestamp::now().map_err(|source| session_runtime_err!(Internal, "clock unavailable", source))
}
