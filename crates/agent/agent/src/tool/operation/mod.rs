//! Supervision of physical native work, which outlives a dropped invocation future.
use crate::prelude::*;

use exec::ClosedNotice;
use id_base::ToolCallId;
use runtime_base::CancellationToken;
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

/// What kind of physical work an operation is.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OperationKind {
    /// A job on the blocking pool.
    Blocking,
    /// A child process.
    Process,
}

/// How an operation ended, as its owner reports it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OperationEnd {
    /// The work returned and its resources are released.
    Completed,
    /// The work returned a failure; its cleanup may have failed too.
    Failed,
    /// The guard was dropped without a report, for example by a panic.
    Dropped,
}

/// Whether work may start, checked at worker entry before any effect.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Entry {
    /// Start the work.
    Proceed,
    /// The call was cancelled; do not start.
    Cancelled,
    /// The call's deadline passed; do not start.
    DeadlineExpired,
}

/// What a supervisor needs to own one operation.
#[derive(Clone, Debug)]
pub struct OperationRequest {
    /// The call the work belongs to.
    pub call_id: ToolCallId,
    /// The kind of work.
    pub kind: OperationKind,
    /// A short static label for diagnostics.
    pub task: &'static str,
    /// Fires on Stop or abort.
    pub cancellation: CancellationToken,
    /// When the work must have started or ended.
    pub deadline: Instant,
}

/// The supervisor-side record of one operation; told once when it ends.
pub trait OperationRecord: Send {
    /// Called exactly once, when the physical work is over.
    fn finished(&mut self, end: OperationEnd);
}

/// Ownership of one physical operation.
///
/// Move the guard into the blocking job or process owner: it is released when
/// that work returns, not when the invocation future is dropped.
pub struct OperationGuard {
    request: OperationRequest,
    record: Option<Box<dyn OperationRecord>>,
}

impl OperationGuard {
    /// Wraps `record` for `request`. Supervisors build guards in `begin`.
    pub fn new(request: OperationRequest, record: Box<dyn OperationRecord>) -> Self {
        Self {
            request,
            record: Some(record),
        }
    }

    /// Returns the request this guard owns.
    pub const fn request(&self) -> &OperationRequest {
        &self.request
    }

    /// Checks cancellation and deadline; call at worker entry before any effect.
    pub fn enter(&self) -> Entry {
        if self.request.cancellation.is_cancelled() {
            Entry::Cancelled
        } else if Instant::now() >= self.request.deadline {
            Entry::DeadlineExpired
        } else {
            Entry::Proceed
        }
    }

    /// Reports the end of the work and releases the operation.
    pub fn finish(mut self, end: OperationEnd) {
        if let Some(mut record) = self.record.take() {
            record.finished(end);
        }
    }
}

impl Drop for OperationGuard {
    fn drop(&mut self) {
        if let Some(mut record) = self.record.take() {
            record.finished(OperationEnd::Dropped);
        }
    }
}

impl fmt::Debug for OperationGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OperationGuard")
            .field("call_id", &self.request.call_id)
            .field("kind", &self.request.kind)
            .field("task", &self.request.task)
            .field("open", &self.record.is_some())
            .finish()
    }
}

/// Owns physical native work for the master. Open and object-safe.
///
/// The supervisor, not the invocation, keeps the call's folder guard share and
/// spool until the work ends, and holds the session fenced while any is unresolved.
pub trait OperationSupervisor: Send + Sync {
    /// Registers physical work before it launches.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Cancelled`] when admission is fenced or shut down;
    /// the work must not start. Nothing is registered on error.
    fn begin(&self, request: OperationRequest) -> Result<OperationGuard, Error>;

    /// Returns what an executor calls once no process of `call` is left, or `None`
    /// when this supervisor needs no confirmation.
    fn closed_notice(&self, _call: ToolCallId) -> Option<ClosedNotice> {
        None
    }
}

/// An in-memory [`OperationSupervisor`] that counts operations; for tests and
/// minimal adaptations. Clones share one ledger.
#[derive(Clone, Debug, Default)]
pub struct OperationLedger {
    state: Arc<LedgerState>,
}

#[derive(Debug, Default)]
struct LedgerState {
    active: AtomicUsize,
    completed: AtomicUsize,
    failed: AtomicUsize,
    dropped: AtomicUsize,
    fenced: AtomicBool,
}

impl OperationLedger {
    /// Creates an empty, unfenced ledger.
    pub fn new() -> Self {
        Self::default()
    }

    /// Refuses all later `begin` calls.
    pub fn fence(&self) {
        self.state.fenced.store(true, Ordering::SeqCst);
    }

    /// Returns the number of operations that have begun and not ended.
    pub fn active(&self) -> usize {
        self.state.active.load(Ordering::SeqCst)
    }

    /// Returns how many operations ended with `end`.
    pub fn ended(&self, end: OperationEnd) -> usize {
        let counter = match end {
            OperationEnd::Completed => &self.state.completed,
            OperationEnd::Failed => &self.state.failed,
            OperationEnd::Dropped => &self.state.dropped,
        };
        counter.load(Ordering::SeqCst)
    }
}

impl OperationSupervisor for OperationLedger {
    fn begin(&self, request: OperationRequest) -> Result<OperationGuard, Error> {
        if self.state.fenced.load(Ordering::SeqCst) {
            return Err(agent_err!(Cancelled, "operation admission is fenced"));
        }
        self.state.active.fetch_add(1, Ordering::SeqCst);
        let record = LedgerRecord {
            state: Arc::clone(&self.state),
        };
        Ok(OperationGuard::new(request, Box::new(record)))
    }
}

struct LedgerRecord {
    state: Arc<LedgerState>,
}

impl OperationRecord for LedgerRecord {
    fn finished(&mut self, end: OperationEnd) {
        let counter = match end {
            OperationEnd::Completed => &self.state.completed,
            OperationEnd::Failed => &self.state.failed,
            OperationEnd::Dropped => &self.state.dropped,
        };
        counter.fetch_add(1, Ordering::SeqCst);
        self.state.active.fetch_sub(1, Ordering::SeqCst);
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    const fn assert_send<T: Send>() {}
    assert_send_sync::<dyn OperationSupervisor>();
    assert_send_sync::<OperationLedger>();
    assert_send::<OperationGuard>();
};
