//! The port implementations; each method delegates to its owning module.
use crate::prelude::*;

use std::path::Path;

use base::BoxFuture;
use event_log::ChainHead;
use event_records::{BlobRef, EventSeq, StopTarget};
use id_base::{ApprovalId, ItemId, TurnId};
use integrity_base::BlobDigest;
use session::{
    ActorInstance, ApprovalRecord, BranchLimits, BranchView, CommitReceipt, Error, EventPage,
    IdempotencyRecord, IdempotencyRef, Lease, MessageRecord, OpenMode, QueueRead, QueueSnapshot,
    SessionCommit, SessionDb, SessionMeta, SessionSnapshot, SessionStore, SessionSummary,
};
use work_queue::{ItemHistory, WorkItem};

use crate::{SqliteSessionDb, SqliteSessionStore};

impl SessionStore for SqliteSessionStore {
    fn create<'a>(
        &'a self,
        path: &'a Path,
        meta: SessionMeta,
        genesis: SessionCommit,
    ) -> BoxFuture<'a, Result<Box<dyn SessionDb>, Error>> {
        Box::pin(async move {
            let db = Self::create(path, meta, genesis).await?;
            Ok(Box::new(db) as Box<dyn SessionDb>)
        })
    }

    fn open<'a>(
        &'a self,
        path: &'a Path,
        mode: OpenMode,
    ) -> BoxFuture<'a, Result<Box<dyn SessionDb>, Error>> {
        Box::pin(async move {
            let db = Self::open(path, mode).await?;
            Ok(Box::new(db) as Box<dyn SessionDb>)
        })
    }
}

impl SessionDb for SqliteSessionDb {
    fn meta(&self) -> BoxFuture<'_, Result<SessionMeta, Error>> {
        Box::pin(self.read_meta())
    }

    fn acquire(
        &self,
        instance: ActorInstance,
        now: Timestamp,
    ) -> BoxFuture<'_, Result<Lease, Error>> {
        Box::pin(self.acquire_lease(instance, now))
    }

    fn verify_chain(&self) -> BoxFuture<'_, Result<ChainHead, Error>> {
        Box::pin(self.verify_log())
    }

    fn load(&self) -> BoxFuture<'_, Result<SessionSnapshot, Error>> {
        Box::pin(self.load_snapshot())
    }

    fn commit<'a>(
        &'a self,
        lease: &'a Lease,
        commit: SessionCommit,
    ) -> BoxFuture<'a, Result<CommitReceipt, Error>> {
        Box::pin(self.write_commit(lease, commit))
    }

    fn rebuild_projections<'a>(
        &'a self,
        lease: &'a Lease,
    ) -> BoxFuture<'a, Result<SessionSummary, Error>> {
        Box::pin(self.rebuild(lease))
    }

    fn read_events(
        &self,
        from_seq: EventSeq,
        max_bytes: u32,
    ) -> BoxFuture<'_, Result<EventPage, Error>> {
        Box::pin(self.read_log(from_seq, max_bytes))
    }

    fn read_queue_since(&self, change_seq: u64) -> BoxFuture<'_, Result<QueueRead, Error>> {
        Box::pin(self.queue_since(change_seq))
    }

    fn queue_snapshot(&self, recent_terminal: u32) -> BoxFuture<'_, Result<QueueSnapshot, Error>> {
        Box::pin(self.snapshot_queue(recent_terminal))
    }

    fn work_item(&self, item: ItemId) -> BoxFuture<'_, Result<Option<WorkItem>, Error>> {
        Box::pin(self.read_work_item(item))
    }

    fn item_history(&self, item: ItemId, limit: u16) -> BoxFuture<'_, Result<ItemHistory, Error>> {
        Box::pin(self.read_item_history(item, limit))
    }

    fn branch_view(
        &self,
        leaf: TurnId,
        limits: BranchLimits,
    ) -> BoxFuture<'_, Result<BranchView, Error>> {
        Box::pin(self.read_branch(leaf, limits))
    }

    fn user_message(&self, turn: TurnId) -> BoxFuture<'_, Result<Option<MessageRecord>, Error>> {
        Box::pin(self.read_user_message(turn))
    }

    fn approval(
        &self,
        approval: ApprovalId,
    ) -> BoxFuture<'_, Result<Option<ApprovalRecord>, Error>> {
        Box::pin(self.read_approval(approval))
    }

    fn stop_targets(&self, stop_item: ItemId) -> BoxFuture<'_, Result<Vec<StopTarget>, Error>> {
        Box::pin(self.read_stop_targets(stop_item))
    }

    fn idempotency(
        &self,
        reference: IdempotencyRef,
    ) -> BoxFuture<'_, Result<Option<IdempotencyRecord>, Error>> {
        Box::pin(self.read_idempotency(reference))
    }

    fn blob_authorised(&self, digest: BlobDigest) -> BoxFuture<'_, Result<bool, Error>> {
        Box::pin(self.read_blob_authorised(digest))
    }

    fn blob(&self, digest: BlobDigest) -> BoxFuture<'_, Result<Option<BlobRef>, Error>> {
        Box::pin(self.read_blob(digest))
    }

    fn close_clean<'a>(&'a self, lease: &'a Lease) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(self.close_lease(lease))
    }
}
