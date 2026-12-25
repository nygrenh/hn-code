//! A session store whose commits a test can hold back, and the request deadline it
//! exercises: a stalled actor answers `Error{timeout}` and the connection stays usable.

use std::{path::Path, time::Duration};

use base::BoxFuture;
use event_records::{BlobRef, EventSeq, StopTarget};
use id_base::{ApprovalId, ItemId, ToolCallId, TurnId};
use integrity_base::BlobDigest;
use protocol::{
    ClientBody, ErrorCode, ErrorDetail, GetMasterInfo, ListQueue, Ping, ServerBody, TimeoutOp,
    WireCodec,
};
use session::{
    ActorInstance, ApprovalListFilter, ApprovalRecord, BranchTurn, ChildCursor, ChildPage,
    CommitReceipt, ContextView, EventPage, IdempotencyRecord, IdempotencyRef, Lease, MessageRecord,
    OpenMode, QueueRead, QueueSnapshot, ReadFrom, ScriptCursor, ScriptPage, SessionCommit,
    SessionDb, SessionMeta, SessionSnapshot, SessionStore, SessionSummary, ThinkingRead,
    ToolCallRecord,
    re_exports::{ChainHead, WorkItem},
};
use time_base::Timestamp;
use tokio::sync::watch;
use work_queue::ItemHistory;

use crate::{
    client::{Client, error},
    fixture::{Master, bounded},
    session, turn,
};

/// Wraps a session store; every database it opens waits for the gate before a commit.
pub(crate) struct GatedSessions {
    pub(crate) inner: Box<dyn SessionStore>,
    pub(crate) gate: watch::Receiver<bool>,
}

impl SessionStore for GatedSessions {
    fn create<'a>(
        &'a self,
        path: &'a Path,
        meta: SessionMeta,
        genesis: SessionCommit,
    ) -> BoxFuture<'a, Result<Box<dyn SessionDb>>> {
        Box::pin(async move {
            let db = self.inner.create(path, meta, genesis).await?;
            Ok(self.wrap(db))
        })
    }

    fn open<'a>(
        &'a self,
        path: &'a Path,
        mode: OpenMode,
    ) -> BoxFuture<'a, Result<Box<dyn SessionDb>>> {
        Box::pin(async move {
            let db = self.inner.open(path, mode).await?;
            Ok(self.wrap(db))
        })
    }
}

impl GatedSessions {
    fn wrap(&self, inner: Box<dyn SessionDb>) -> Box<dyn SessionDb> {
        Box::new(GatedDb {
            inner,
            gate: self.gate.clone(),
        })
    }
}

struct GatedDb {
    inner: Box<dyn SessionDb>,
    gate: watch::Receiver<bool>,
}

type Result<T> = std::result::Result<T, session::Error>;

impl SessionDb for GatedDb {
    fn read_children(
        &self,
        parent: ToolCallId,
        cursor: Option<ChildCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<ChildPage>> {
        self.inner.read_children(parent, cursor, byte_limit)
    }

    fn read_open_children(
        &self,
        parent: ToolCallId,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<session::OpenChildren>> {
        self.inner.read_open_children(parent, byte_limit)
    }

    fn branch_calls(
        &self,
        leaf: TurnId,
        filter: session::CallFilter,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<session::CallHead>>> {
        self.inner.branch_calls(leaf, filter, limit)
    }
    fn parent_turn(&self, turn: TurnId) -> BoxFuture<'_, Result<Option<session::ParentTurn>>> {
        self.inner.parent_turn(turn)
    }

    fn read_scripts(
        &self,
        turn: TurnId,
        cursor: Option<ScriptCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<ScriptPage>> {
        self.inner.read_scripts(turn, cursor, byte_limit)
    }

    fn tool_call(&self, call: ToolCallId) -> BoxFuture<'_, Result<Option<ToolCallRecord>>> {
        self.inner.tool_call(call)
    }

    fn store_manifest(&self, turn: TurnId) -> BoxFuture<'_, Result<Option<BlobRef>>> {
        self.inner.store_manifest(turn)
    }
    fn seen_files(&self, turn: TurnId) -> BoxFuture<'_, Result<session::SeenFilesRecord>> {
        self.inner.seen_files(turn)
    }

    fn list_approvals(
        &self,
        filter: ApprovalListFilter,
        before: Option<EventSeq>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<ApprovalRecord>>> {
        self.inner.list_approvals(filter, before, limit)
    }

    fn meta(&self) -> BoxFuture<'_, Result<SessionMeta>> {
        self.inner.meta()
    }

    fn acquire(&self, instance: ActorInstance, now: Timestamp) -> BoxFuture<'_, Result<Lease>> {
        self.inner.acquire(instance, now)
    }

    fn verify_chain(&self) -> BoxFuture<'_, Result<ChainHead>> {
        self.inner.verify_chain()
    }

    fn load(&self) -> BoxFuture<'_, Result<SessionSnapshot>> {
        self.inner.load()
    }

    fn commit<'a>(
        &'a self,
        lease: &'a Lease,
        commit: SessionCommit,
    ) -> BoxFuture<'a, Result<CommitReceipt>> {
        let mut gate = self.gate.clone();
        Box::pin(async move {
            // Held before the store starts, so dropping this future writes nothing.
            let _open = gate.wait_for(|open| *open).await.is_ok();
            self.inner.commit(lease, commit).await
        })
    }

    fn rebuild_projections<'a>(
        &'a self,
        lease: &'a Lease,
    ) -> BoxFuture<'a, Result<SessionSummary>> {
        self.inner.rebuild_projections(lease)
    }

    fn read_events(&self, from_seq: EventSeq, max_bytes: u32) -> BoxFuture<'_, Result<EventPage>> {
        self.inner.read_events(from_seq, max_bytes)
    }

    fn read_queue_since(&self, change_seq: u64) -> BoxFuture<'_, Result<QueueRead>> {
        self.inner.read_queue_since(change_seq)
    }

    fn queue_snapshot(&self, recent_terminal: u32) -> BoxFuture<'_, Result<QueueSnapshot>> {
        self.inner.queue_snapshot(recent_terminal)
    }

    fn work_item(&self, item: ItemId) -> BoxFuture<'_, Result<Option<WorkItem>>> {
        self.inner.work_item(item)
    }

    fn item_history(&self, item: ItemId, limit: u16) -> BoxFuture<'_, Result<ItemHistory>> {
        self.inner.item_history(item, limit)
    }

    fn read_context(
        &self,
        leaf: TurnId,
        from: ReadFrom,
        thinking: ThinkingRead,
    ) -> BoxFuture<'_, Result<ContextView>> {
        self.inner.read_context(leaf, from, thinking)
    }

    fn read_turn(&self, turn: TurnId) -> BoxFuture<'_, Result<BranchTurn>> {
        self.inner.read_turn(turn)
    }

    fn user_message(&self, turn: TurnId) -> BoxFuture<'_, Result<Option<MessageRecord>>> {
        self.inner.user_message(turn)
    }

    fn approval(&self, approval: ApprovalId) -> BoxFuture<'_, Result<Option<ApprovalRecord>>> {
        self.inner.approval(approval)
    }

    fn stop_targets(&self, stop_item: ItemId) -> BoxFuture<'_, Result<Vec<StopTarget>>> {
        self.inner.stop_targets(stop_item)
    }

    fn idempotency(
        &self,
        reference: IdempotencyRef,
    ) -> BoxFuture<'_, Result<Option<IdempotencyRecord>>> {
        self.inner.idempotency(reference)
    }

    fn blob_authorised(&self, digest: BlobDigest) -> BoxFuture<'_, Result<bool>> {
        self.inner.blob_authorised(digest)
    }

    fn blob(&self, digest: BlobDigest) -> BoxFuture<'_, Result<Option<BlobRef>>> {
        self.inner.blob(digest)
    }

    fn close_clean<'a>(&'a self, lease: &'a Lease) -> BoxFuture<'a, Result<()>> {
        self.inner.close_clean(lease)
    }
}

/// How many items the session's queue holds or held.
async fn queued(client: &mut Client, session: id_base::SessionId) -> usize {
    let list = ListQueue {
        session_id: session,
        include_terminal: 16,
    };
    match client.request(ClientBody::ListQueue(list)).await {
        ServerBody::QueuePage(page) => page.items.len(),
        other => panic!("not listed: {other:?}"),
    }
}

/// Long enough for every request that is not stalled, also on a loaded machine.
const REQUEST_DEADLINE: Duration = Duration::from_secs(2);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_actor_stalled_past_the_request_deadline_answers_timeout_and_the_connection_stays() {
    bounded(async {
        // The setup keeps the default deadline: only the stalled request may reach the short one.
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        let session = session(&master, &mut client).await;
        drop(client);
        let master = master
            .restart_with(|parts| parts.request_deadline = REQUEST_DEADLINE)
            .await;
        let mut client = Client::paired(&master, WireCodec::Postcard).await;
        assert_eq!(queued(&mut client, session).await, 0);
        master.session_gate.close();
        let started = std::time::Instant::now();
        let stalled = error(client.request(turn(session, "stalled")).await);
        let waited = started.elapsed();
        assert_eq!(stalled.code, ErrorCode::TIMEOUT);
        assert_eq!(
            stalled.detail().unwrap(),
            Some(ErrorDetail::Timeout {
                op: TimeoutOp::REQUEST
            })
        );
        assert!(
            waited >= REQUEST_DEADLINE,
            "not before the deadline: {waited:?}"
        );
        // The connection stays usable while the actor is still stalled.
        match client.request(ClientBody::Ping(Ping { nonce: 7 })).await {
            ServerBody::Pong(pong) => assert_eq!(pong.nonce, 7),
            other => panic!("expected a pong, got {other:?}"),
        }
        assert!(matches!(
            client
                .request(ClientBody::GetMasterInfo(GetMasterInfo::default()))
                .await,
            ServerBody::MasterInfo(_)
        ));
        master.session_gate.open();
        // The stalled commit lands after the gate opens; the actor stays healthy.
        assert!(matches!(
            client.request(turn(session, "after")).await,
            ServerBody::Enqueued(_)
        ));
        assert_eq!(queued(&mut client, session).await, 2);
        master.stop().await;
    })
    .await;
}
