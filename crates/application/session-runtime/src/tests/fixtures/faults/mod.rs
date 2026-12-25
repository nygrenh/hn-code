//! A session store that delegates to SQLite and injects one fault into a chosen step.
use crate::prelude::*;

use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use agent::re_exports::BoxFuture;
use event_records::EventBody;
use runtime_base::CancellationToken;
use session::{
    ActorInstance, ApprovalRecord, BranchTurn, CommitReceipt, ContextView, EventPage,
    IdempotencyRecord, IdempotencyRef, Lease, MessageRecord, OpenMode, QueueRead, QueueSnapshot,
    SessionCommit, SessionDb, SessionMeta, SessionSnapshot, SessionStore, SessionSummary,
    re_exports::{
        ApprovalId, BlobDigest, BlobRef, ChainHead, EventSeq, ItemId, StopTarget, Timestamp, TurnId,
    },
};
use session_sqlite::SqliteSessionStore;
use tokio::sync::Notify;
use work_queue::{ItemHistory, WorkItem};

/// Which commit the fault hits.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Target {
    /// The commit holding `Recovered`.
    Recovery,
    /// The commit holding `BlockCompleted`.
    BlockCompleted,
    /// The commit holding `TurnStarted`.
    TurnStarted,
    /// The commit holding `ApprovalRequested`.
    ApprovalRequested,
    /// The commit completing a script's child.
    ChildCompleted,
    /// The commit completing a script.
    ParentCompleted,
    /// The commit with this many commits before it since arming.
    Nth(usize),
}

/// What happens to the targeted commit.
#[derive(Clone, Debug)]
pub(crate) enum Fault {
    /// Never reaches the database: the process dies before `COMMIT`.
    HangBefore,
    /// Commits, then never answers: the process dies after `COMMIT`.
    HangAfter,
    /// Waits for the release, then commits.
    HoldBefore(Arc<Notify>),
    /// Commits, then answers after the release.
    HoldAfter(Arc<Notify>),
    /// Cancels the token, then commits: a shutdown landing during the commit.
    Cancel(CancellationToken),
    /// Fails with this store error and writes nothing.
    Fail(session::ErrorKind),
}

/// Fires once on the first commit matching its target.
#[derive(Debug)]
pub(crate) struct Rule {
    target: Target,
    fault: Fault,
    fired: AtomicBool,
    seen: AtomicUsize,
    /// Notified when the fault fired.
    pub(crate) hit: Notify,
}

impl Rule {
    pub(crate) fn new(target: Target, fault: Fault) -> Arc<Self> {
        Arc::new(Self {
            target,
            fault,
            fired: AtomicBool::new(false),
            seen: AtomicUsize::new(0),
            hit: Notify::new(),
        })
    }

    fn matches(&self, commit: &SessionCommit) -> bool {
        if let Target::Nth(nth) = self.target {
            return self.seen.fetch_add(1, Ordering::SeqCst) == nth;
        }
        commit.events().iter().any(|event| {
            matches!(
                (self.target, event.record.record().decode_body()),
                (Target::Recovery, Ok(EventBody::Recovered(_)))
                    | (Target::BlockCompleted, Ok(EventBody::BlockCompleted(_)))
                    | (Target::TurnStarted, Ok(EventBody::TurnStarted(_)))
                    | (
                        Target::ApprovalRequested,
                        Ok(EventBody::ApprovalRequested(_))
                    )
            ) || matches!(
                (self.target, event.record.record().decode_body()),
                (Target::ChildCompleted, Ok(EventBody::ToolCallCompleted(end)))
                    if end.child_digest.is_none()
            ) || matches!(
                (self.target, event.record.record().decode_body()),
                (Target::ParentCompleted, Ok(EventBody::ToolCallCompleted(end)))
                    if end.child_digest.is_some()
            )
        })
    }

    fn take(&self, commit: &SessionCommit) -> Option<Fault> {
        (self.matches(commit) && !self.fired.swap(true, Ordering::SeqCst))
            .then(|| self.fault.clone())
    }
}

type Slot = Arc<Mutex<Option<Arc<Rule>>>>;

/// Holds the next `blob` row read until released.
#[derive(Debug, Default)]
pub(crate) struct BlobGate {
    /// Notified when a read reached the gate.
    pub(crate) reached: Notify,
    /// Lets the held read go on.
    pub(crate) release: Notify,
}

type GateSlot = Arc<Mutex<Option<Arc<BlobGate>>>>;

/// SQLite with an optional commit fault and an optional verification failure.
#[derive(Debug, Default)]
pub(crate) struct FaultyStore {
    inner: SqliteSessionStore,
    /// Shared with every open database, so arming applies to running actors too.
    rule: Slot,
    blob_gate: GateSlot,
    /// `blob` row reads of every open database.
    pub(crate) blob_reads: Arc<AtomicUsize>,
    /// `verify_chain` fails as the store does for an unknown kind on the master.
    pub(crate) unknown_kind: AtomicBool,
}

impl FaultyStore {
    pub(crate) fn arm(&self, rule: Arc<Rule>) {
        *self.rule.lock().expect("lock") = Some(rule);
    }

    /// Gates the next `blob` row read of any open database.
    pub(crate) fn gate_blob_read(&self, gate: Arc<BlobGate>) {
        *self.blob_gate.lock().expect("lock") = Some(gate);
    }

    fn wrap(&self, db: Box<dyn SessionDb>) -> Box<dyn SessionDb> {
        Box::new(FaultyDb {
            inner: db,
            rule: Arc::clone(&self.rule),
            blob_gate: Arc::clone(&self.blob_gate),
            blob_reads: Arc::clone(&self.blob_reads),
            unknown_kind: self.unknown_kind.load(Ordering::SeqCst),
        })
    }
}

impl SessionStore for FaultyStore {
    fn create<'a>(
        &'a self,
        path: &'a Path,
        meta: SessionMeta,
        genesis: SessionCommit,
    ) -> BoxFuture<'a, Result<Box<dyn SessionDb>, session::Error>> {
        Box::pin(async move { Ok(self.wrap(self.inner.create(path, meta, genesis).await?)) })
    }

    fn open<'a>(
        &'a self,
        path: &'a Path,
        mode: OpenMode,
    ) -> BoxFuture<'a, Result<Box<dyn SessionDb>, session::Error>> {
        Box::pin(async move { Ok(self.wrap(self.inner.open(path, mode).await?)) })
    }
}

struct FaultyDb {
    inner: Box<dyn SessionDb>,
    rule: Slot,
    blob_gate: GateSlot,
    blob_reads: Arc<AtomicUsize>,
    unknown_kind: bool,
}

impl SessionDb for FaultyDb {
    fn meta(&self) -> BoxFuture<'_, Result<SessionMeta, session::Error>> {
        self.inner.meta()
    }

    fn acquire(
        &self,
        instance: ActorInstance,
        now: Timestamp,
    ) -> BoxFuture<'_, Result<Lease, session::Error>> {
        self.inner.acquire(instance, now)
    }

    fn verify_chain(&self) -> BoxFuture<'_, Result<ChainHead, session::Error>> {
        if !self.unknown_kind {
            return self.inner.verify_chain();
        }
        Box::pin(async {
            Err(session::Error::new(
                session::ErrorKind::Corrupt {
                    entity: session::SessionEntity::Event,
                    detail: "kind",
                },
                "unknown event kind on the master",
            ))
        })
    }

    fn load(&self) -> BoxFuture<'_, Result<SessionSnapshot, session::Error>> {
        self.inner.load()
    }

    fn commit<'a>(
        &'a self,
        lease: &'a Lease,
        commit: SessionCommit,
    ) -> BoxFuture<'a, Result<CommitReceipt, session::Error>> {
        let rule = self.rule.lock().expect("lock").clone();
        let fault = rule
            .as_ref()
            .and_then(|rule| rule.take(&commit).map(|fault| (Arc::clone(rule), fault)));
        Box::pin(async move {
            let Some((rule, fault)) = fault else {
                return self.inner.commit(lease, commit).await;
            };
            match fault {
                Fault::HangBefore => {
                    rule.hit.notify_one();
                    std::future::pending().await
                }
                Fault::HangAfter => {
                    self.inner.commit(lease, commit).await?;
                    rule.hit.notify_one();
                    std::future::pending().await
                }
                Fault::HoldBefore(release) => {
                    rule.hit.notify_one();
                    release.notified().await;
                    self.inner.commit(lease, commit).await
                }
                Fault::HoldAfter(release) => {
                    let receipt = self.inner.commit(lease, commit).await?;
                    rule.hit.notify_one();
                    release.notified().await;
                    Ok(receipt)
                }
                Fault::Cancel(token) => {
                    token.cancel();
                    self.inner.commit(lease, commit).await
                }
                Fault::Fail(kind) => {
                    rule.hit.notify_one();
                    Err(session::Error::new(kind, "injected store fault"))
                }
            }
        })
    }

    fn rebuild_projections<'a>(
        &'a self,
        lease: &'a Lease,
    ) -> BoxFuture<'a, Result<SessionSummary, session::Error>> {
        self.inner.rebuild_projections(lease)
    }

    fn read_events(
        &self,
        from_seq: EventSeq,
        max_bytes: u32,
    ) -> BoxFuture<'_, Result<EventPage, session::Error>> {
        self.inner.read_events(from_seq, max_bytes)
    }

    fn read_queue_since(
        &self,
        change_seq: u64,
    ) -> BoxFuture<'_, Result<QueueRead, session::Error>> {
        self.inner.read_queue_since(change_seq)
    }

    fn queue_snapshot(
        &self,
        recent_terminal: u32,
    ) -> BoxFuture<'_, Result<QueueSnapshot, session::Error>> {
        self.inner.queue_snapshot(recent_terminal)
    }

    fn work_item(&self, item: ItemId) -> BoxFuture<'_, Result<Option<WorkItem>, session::Error>> {
        self.inner.work_item(item)
    }

    fn item_history(
        &self,
        item: ItemId,
        limit: u16,
    ) -> BoxFuture<'_, Result<ItemHistory, session::Error>> {
        self.inner.item_history(item, limit)
    }

    fn read_context(
        &self,
        leaf: TurnId,
        from: session::ReadFrom,
        thinking: session::ThinkingRead,
    ) -> BoxFuture<'_, Result<ContextView, session::Error>> {
        self.inner.read_context(leaf, from, thinking)
    }

    fn read_turn(&self, turn: TurnId) -> BoxFuture<'_, Result<BranchTurn, session::Error>> {
        self.inner.read_turn(turn)
    }

    fn read_children(
        &self,
        parent: session::re_exports::ToolCallId,
        cursor: Option<session::ChildCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<session::ChildPage, session::Error>> {
        self.inner.read_children(parent, cursor, byte_limit)
    }
    fn read_open_children(
        &self,
        parent: session::re_exports::ToolCallId,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<session::OpenChildren, session::Error>> {
        self.inner.read_open_children(parent, byte_limit)
    }
    fn branch_calls(
        &self,
        leaf: TurnId,
        filter: session::CallFilter,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<session::CallHead>, session::Error>> {
        self.inner.branch_calls(leaf, filter, limit)
    }
    fn parent_turn(
        &self,
        turn: TurnId,
    ) -> BoxFuture<'_, Result<Option<session::ParentTurn>, session::Error>> {
        self.inner.parent_turn(turn)
    }

    fn read_scripts(
        &self,
        turn: TurnId,
        cursor: Option<session::ScriptCursor>,
        byte_limit: u32,
    ) -> BoxFuture<'_, Result<session::ScriptPage, session::Error>> {
        self.inner.read_scripts(turn, cursor, byte_limit)
    }
    fn tool_call(
        &self,
        call: session::re_exports::ToolCallId,
    ) -> BoxFuture<'_, Result<Option<session::ToolCallRecord>, session::Error>> {
        self.inner.tool_call(call)
    }
    fn store_manifest(
        &self,
        turn: TurnId,
    ) -> BoxFuture<'_, Result<Option<BlobRef>, session::Error>> {
        self.inner.store_manifest(turn)
    }

    fn seen_files(
        &self,
        turn: TurnId,
    ) -> BoxFuture<'_, Result<session::SeenFilesRecord, session::Error>> {
        self.inner.seen_files(turn)
    }
    fn list_approvals(
        &self,
        filter: session::ApprovalListFilter,
        before: Option<EventSeq>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<ApprovalRecord>, session::Error>> {
        self.inner.list_approvals(filter, before, limit)
    }
    fn user_message(
        &self,
        turn: TurnId,
    ) -> BoxFuture<'_, Result<Option<MessageRecord>, session::Error>> {
        self.inner.user_message(turn)
    }

    fn approval(
        &self,
        approval: ApprovalId,
    ) -> BoxFuture<'_, Result<Option<ApprovalRecord>, session::Error>> {
        self.inner.approval(approval)
    }

    fn stop_targets(
        &self,
        stop_item: ItemId,
    ) -> BoxFuture<'_, Result<Vec<StopTarget>, session::Error>> {
        self.inner.stop_targets(stop_item)
    }

    fn idempotency(
        &self,
        reference: IdempotencyRef,
    ) -> BoxFuture<'_, Result<Option<IdempotencyRecord>, session::Error>> {
        self.inner.idempotency(reference)
    }

    fn blob_authorised(&self, digest: BlobDigest) -> BoxFuture<'_, Result<bool, session::Error>> {
        self.inner.blob_authorised(digest)
    }

    fn blob(&self, digest: BlobDigest) -> BoxFuture<'_, Result<Option<BlobRef>, session::Error>> {
        self.blob_reads.fetch_add(1, Ordering::SeqCst);
        let gate = self.blob_gate.lock().expect("lock").take();
        Box::pin(async move {
            if let Some(gate) = gate {
                let released = gate.release.notified();
                gate.reached.notify_one();
                released.await;
            }
            self.inner.blob(digest).await
        })
    }

    fn close_clean<'a>(&'a self, lease: &'a Lease) -> BoxFuture<'a, Result<(), session::Error>> {
        self.inner.close_clean(lease)
    }
}
