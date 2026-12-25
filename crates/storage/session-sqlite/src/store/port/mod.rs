//! The port implementations; each method delegates to its owning module.
use crate::prelude::*;

use std::path::Path;

use base::BoxFuture;
use event_log::ChainHead;
use event_records::{BlobRef, EventSeq, StopTarget};
use id_base::{ApprovalId, ItemId, ToolCallId, TurnId};
use integrity_base::BlobDigest;
use session::{
    ActorInstance, ApprovalRecord, BranchTurn, CallFilter, CallHead, ChildCursor, ChildPage,
    CommitReceipt, ContextView, Error, EventPage, IdempotencyRecord, IdempotencyRef, Lease,
    MessageRecord, OpenChildren, OpenMode, ParentTurn, QueueRead, QueueSnapshot, ReadFrom,
    ScriptCursor, ScriptPage, SeenFilesRecord, SessionCommit, SessionDb, SessionMeta,
    SessionSnapshot, SessionStore, SessionSummary, ThinkingRead,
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

    fn read_context(
        &self,
        leaf: TurnId,
        from: ReadFrom,
        thinking: ThinkingRead,
    ) -> BoxFuture<'_, Result<ContextView, Error>> {
        Box::pin(self.read_context_of(leaf, from, thinking))
    }

    fn read_turn(&self, turn: TurnId) -> BoxFuture<'_, Result<BranchTurn, Error>> {
        Box::pin(self.read_one_turn(turn))
    }

    fn branch_calls(
        &self,
        leaf: TurnId,
        filter: CallFilter,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<CallHead>, Error>> {
        Box::pin(self.read_branch_calls(leaf, filter, limit))
    }

    fn tool_call(
        &self,
        call: ToolCallId,
    ) -> BoxFuture<'_, Result<Option<session::ToolCallRecord>, Error>> {
        Box::pin(async move {
            let mut tx = self.begin_read().await?;
            crate::projection::select_tool_call(&mut tx, call).await
        })
    }

    fn read_children(
        &self,
        parent: ToolCallId,
        cursor: Option<ChildCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<ChildPage, Error>> {
        Box::pin(self.children_page(parent, cursor, byte_limit))
    }

    fn read_open_children(
        &self,
        parent: ToolCallId,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<OpenChildren, Error>> {
        Box::pin(self.open_children(parent, byte_limit))
    }

    fn parent_turn(&self, turn: TurnId) -> BoxFuture<'_, Result<Option<ParentTurn>, Error>> {
        Box::pin(async move {
            let mut tx = self.begin_read().await?;
            crate::projection::select_parent_turn(&mut tx, turn).await
        })
    }

    fn read_scripts(
        &self,
        turn: TurnId,
        cursor: Option<ScriptCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<ScriptPage, Error>> {
        Box::pin(self.scripts_page(turn, cursor, byte_limit))
    }

    fn store_manifest(&self, turn: TurnId) -> BoxFuture<'_, Result<Option<BlobRef>, Error>> {
        Box::pin(async move {
            let mut tx = self.begin_read().await?;
            let row = crate::projection::select_turn(&mut tx, turn)
                .await?
                .ok_or_else(|| crate::error::not_found(SessionEntity::Turn))?;
            Ok(row.store_manifest)
        })
    }

    fn seen_files(&self, turn: TurnId) -> BoxFuture<'_, Result<SeenFilesRecord, Error>> {
        Box::pin(async move {
            let mut tx = self.begin_read().await?;
            let row = crate::projection::select_turn(&mut tx, turn)
                .await?
                .ok_or_else(|| crate::error::not_found(SessionEntity::Turn))?;
            Ok(row.seen_files)
        })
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

    fn list_approvals(
        &self,
        filter: session::ApprovalListFilter,
        before: Option<event_records::EventSeq>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<ApprovalRecord>, Error>> {
        Box::pin(self.read_approval_page(filter, before, limit))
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
