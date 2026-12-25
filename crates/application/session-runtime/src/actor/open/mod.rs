//! Actor open: lease, whole-chain verify, load, recovery (S3-3 §8.5).
use crate::prelude::*;

use std::{collections::BTreeMap, path::Path, sync::Arc};

use runtime_base::CancellationToken;
use session::{
    OpenMode, RecoveryInput, Session, SessionDb, SessionKey,
    re_exports::{InterruptReason, RecoveryReason},
};
use tokio::sync::mpsc;

use crate::{
    ActorConfig, ContextMeter, ContextMeterParts, RuntimeEntity, SessionHandle, SessionPorts,
    active_slot::ActiveSlot,
    context_usage::UsageFeed,
    ids,
    live::Live,
    project_folder::FolderLock,
    publish::{Publisher, Waiting},
};

use super::{SessionActor, bounded_store, now};

// Child requests are serial per turn; a few slots cover the in-flight ones.
const CHILD_INBOX: usize = 8;

impl SessionActor {
    /// Opens the session database at `path` as its single writer.
    ///
    /// Steps: open with migrations, check the identity against `key`, take the lease
    /// (`fence + 1`), stream-verify the whole chain, load the projections (rebuilding
    /// them when their head disagrees with the log), then commit recovery when an item
    /// was running: open blocks aborted, `TurnFinished{interrupted}`, item
    /// `Interrupted{effects}`. Nothing is re-run, except that an untitled session whose
    /// newest title job was interrupted, or never enqueued, gets a fresh `GenerateTitle`.
    /// Leftover spool files, including open-block spills, are removed.
    ///
    /// The returned actor does nothing until [`Self::run`] is polled; the caller's
    /// supervisor owns that task. `parent` cancels it.
    ///
    /// # Errors
    ///
    /// `NotFound{Session}` when the database belongs to another session or master,
    /// `Session` with `Corrupt` for a broken chain, `SchemaMismatch` and other store
    /// kinds, `Timeout` past `store_op_deadline`, and `Entropy`. Each step before the
    /// lease writes nothing; after it, the lease stays taken and the next open recovers.
    ///
    /// # Cancellation
    ///
    /// Each store step is atomic; dropping the future between steps leaves the database
    /// consistent, with at most a taken lease.
    pub async fn open(
        path: &Path,
        key: SessionKey,
        ports: SessionPorts,
        config: ActorConfig,
        parent: &CancellationToken,
    ) -> Result<(Self, SessionHandle), Error> {
        let deadline = config.parts().store_op_deadline;
        let db: Arc<dyn SessionDb> = Arc::from(
            bounded_store(
                deadline,
                ports.store.open(path, OpenMode::Writer),
                "session database open failed",
            )
            .await?,
        );
        let meta = bounded_store(deadline, db.meta(), "session identity read failed").await?;
        if meta.key() != key {
            return Err(session_runtime_err!(
                NotFound {
                    entity: RuntimeEntity::Session
                },
                "database belongs to another session"
            ));
        }
        let lease = bounded_store(
            deadline,
            db.acquire(ids::instance()?, now()?),
            "lease failed",
        )
        .await?;
        let head = bounded_store(deadline, db.verify_chain(), "chain verification failed").await?;
        let mut snapshot = bounded_store(deadline, db.load(), "session load failed").await?;
        if snapshot.summary.head != head {
            bounded_store(
                deadline,
                db.rebuild_projections(&lease),
                "projection rebuild failed",
            )
            .await?;
            snapshot = bounded_store(deadline, db.load(), "session load failed").await?;
        }
        let attempts = snapshot.attempts.clone();
        let queue_head = snapshot.queue.next_change_seq.saturating_sub(1);
        let parts = config.parts();
        let session = Session::restore(snapshot, parts.queue_limits)
            .map_err(|source| Error::session(source, "session state is inconsistent"))?;
        let summary = session
            .summary()
            .cloned()
            .ok_or_else(|| session_runtime_err!(Internal, "a restored session has a summary"))?;
        let (control_tx, control) = mpsc::channel(parts.control_inbox);
        let (work_tx, work) = mpsc::channel(parts.work_inbox);
        let (child_tx, child_rx) = mpsc::channel(CHILD_INBOX);
        let publisher = Publisher::new(
            parts.notifier_capacity,
            key.session_id,
            &summary,
            Waiting::of(&session),
            queue_head,
        );
        let handle = SessionHandle::new(
            key.session_id,
            control_tx,
            work_tx,
            publisher.status(),
            publisher.index(),
        );
        let token = parent.child();
        let meter = ContextMeter::new(ContextMeterParts {
            db: Arc::clone(&db),
            models: Arc::clone(&ports.models),
            blobs: Arc::clone(&ports.blobs),
            tools: Arc::clone(&ports.tools),
            folder: ports.project.folder.as_path().to_path_buf(),
            deadline,
        });
        let usage = UsageFeed::new(meter, parts.usage_interval, &token);
        let active = ActiveSlot::new(Arc::clone(&ports.resources), key.session_id);
        let folder = FolderLock::new(parts.resource_wait_max);
        let mut actor = Self {
            key,
            config,
            ports,
            db,
            lease,
            session,
            publisher,
            live: Arc::new(Live::new(parts.delta_capacity)),
            control,
            work,
            child_tx,
            child_rx,
            token,
            usage,
            folder,
            turn: None,
            summary: None,
            job: None,
            background: None,
            admission: None,
            asked_for: None,
            active,
            approvals: BTreeMap::new(),
            block_spools: BTreeMap::new(),
            accepting: true,
            archived: false,
            ids: ids::OsIds,
            #[cfg(test)]
            faults: super::Faults::default(),
        };
        let executing = actor
            .session
            .queue()
            .items()
            .any(|item| item.state().is_executing());
        if executing || !attempts.is_empty() {
            let calls = actor.open_spool_owners();
            let spools = actor.spooled_outputs(&calls).await;
            let input = RecoveryInput {
                reason: InterruptReason::Crash,
                recovery_reason: if lease.prior_clean() {
                    RecoveryReason::UncleanShutdown
                } else {
                    RecoveryReason::Crash
                },
                prior_fence: lease.fence().get().saturating_sub(1),
                attempts,
                spools,
                at: now()?,
            };
            let planned = actor
                .session
                .recover(&input, &mut actor.ids)
                .map_err(|source| Error::session(source, "recovery planning failed"))?;
            actor.commit(planned).await?;
        }
        // Nothing runs now: every spool belongs to a finished call or item.
        actor.discard_spools(&[]).await;
        actor.requeue_title().await?;
        Ok((actor, handle))
    }

    /// Installs test fault hooks.
    #[cfg(test)]
    pub(crate) fn with_faults(mut self, faults: super::Faults) -> Self {
        self.faults = faults;
        self
    }
}
