//! The child-call port of one script: queueing, byte budgets and the abort latch.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

use agent::{
    BodyKind, CancelReason, MAX_RESULT_FIELD_TEXT_BYTES, MAX_RESULT_FIELDS,
    MAX_RESULT_INLINE_BYTES, ResultBody, ScriptResult, SubCallOutcome, SubCallRequest,
    SubCallStatus, SubCallTicket, SubCalls, ToolDescriptor, re_exports::BoxFuture,
};
use runtime_base::CancellationToken;
use session::re_exports::ToolCallId;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

use super::Halt;
use crate::ApprovalCancel;

// Charged per pending call on top of its argument bytes.
const ENTRY_OVERHEAD: usize = 1024;

/// Largest typed result held in memory for one child.
pub(crate) const MAX_RESULT_BYTES: usize =
    MAX_RESULT_INLINE_BYTES + MAX_RESULT_FIELDS * MAX_RESULT_FIELD_TEXT_BYTES;

/// Largest charge of one pending call.
pub(crate) const MAX_INTENT_BYTES: usize = agent::MAX_TOOL_ARGS_BYTES + ENTRY_OVERHEAD;

/// Why a script's admission closed; the first reason decides how the parent ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AbortReason {
    /// The script completed.
    Ended,
    /// The adapter or its helper failed.
    Failed,
    /// The turn is ending.
    Halt,
    /// A child was refused, denied, or its approval timed out.
    Permission,
    /// A child ran past its deadline.
    Deadline,
    /// A steer waits for the call boundary.
    Steer,
}

/// The first abort and the text that explains it to the model.
#[derive(Clone, Debug)]
pub(super) struct Latch {
    pub(super) reason: AbortReason,
    pub(super) detail: String,
}

/// A queued child call.
pub(super) struct Request {
    pub(super) request: SubCallRequest,
    pub(super) reply: oneshot::Sender<Result<SubCallTicket, agent::Error>>,
    pub(super) reservation: OwnedSemaphorePermit,
}

/// A committed outcome with the result memory it holds until delivery.
pub(super) struct Delivery {
    pub(super) outcome: SubCallOutcome,
    pub(super) held: Option<OwnedSemaphorePermit>,
}

pub(super) struct Intake {
    send: mpsc::UnboundedSender<Request>,
    pending_bytes: Arc<Semaphore>,
    result_bytes: Arc<Semaphore>,
    /// Fires when admission closes: nothing new is requested or started.
    pub(super) token: CancellationToken,
    /// Fires when started children must stop too.
    pub(super) execution_token: CancellationToken,
    latch: Mutex<Option<Latch>>,
    denied: AtomicBool,
    halted: AtomicBool,
    /// A Stop or a spent budget ended the turn.
    turn_cut: AtomicBool,
    delivered: Arc<AtomicU32>,
    reads_delivered: Arc<AtomicU32>,
    reads_admitted: AtomicU32,
}

impl Intake {
    pub(super) fn new(
        max_pending_bytes: usize,
        max_result_bytes: usize,
    ) -> (Self, mpsc::UnboundedReceiver<Request>) {
        let (send, receive) = mpsc::unbounded_channel();
        let intake = Self {
            send,
            pending_bytes: Arc::new(Semaphore::new(max_pending_bytes)),
            result_bytes: Arc::new(Semaphore::new(max_result_bytes)),
            token: CancellationToken::new(),
            execution_token: CancellationToken::new(),
            latch: Mutex::new(None),
            denied: AtomicBool::new(false),
            halted: AtomicBool::new(false),
            turn_cut: AtomicBool::new(false),
            delivered: Arc::new(AtomicU32::new(0)),
            reads_delivered: Arc::new(AtomicU32::new(0)),
            reads_admitted: AtomicU32::new(0),
        };
        (intake, receive)
    }

    fn lock(&self) -> MutexGuard<'_, Option<Latch>> {
        self.latch.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Closes admission. A steer lets started children finish; every other reason stops them.
    pub(super) fn abort(&self, reason: AbortReason, detail: impl Into<String>) {
        if reason == AbortReason::Permission {
            self.denied.store(true, Ordering::SeqCst);
        }
        if reason == AbortReason::Halt {
            self.halted.store(true, Ordering::SeqCst);
        }
        let first = self
            .lock()
            .get_or_insert_with(|| Latch {
                reason,
                detail: detail.into(),
            })
            .reason;
        if first != AbortReason::Steer
            || matches!(reason, AbortReason::Halt | AbortReason::Permission)
        {
            self.execution_token.cancel();
        }
        self.token.cancel();
    }

    /// Closes admission because the turn ends with `halt`.
    pub(super) fn end_turn(&self, halt: &Halt) {
        if halt.is_stop_or_budget() {
            self.turn_cut.store(true, Ordering::SeqCst);
        }
        self.abort(AbortReason::Halt, "turn ended");
    }

    /// How an approval still pending now is resolved.
    pub(super) fn approval_cancel(&self) -> ApprovalCancel {
        if self.turn_cut.load(Ordering::SeqCst) {
            ApprovalCancel::TurnHalt
        } else {
            ApprovalCancel::ParentAbort
        }
    }

    pub(super) fn latch(&self) -> Option<Latch> {
        self.lock().clone()
    }

    pub(super) fn reason(&self) -> Option<AbortReason> {
        self.lock().as_ref().map(|latch| latch.reason)
    }

    /// Whether the turn is ending, even after another first reason.
    pub(super) fn halted(&self) -> bool {
        self.halted.load(Ordering::SeqCst)
    }

    /// Whether any child was refused or denied, even after another first reason.
    pub(super) fn denied(&self) -> bool {
        self.denied.load(Ordering::SeqCst)
    }

    /// Waits until the largest result of `tool` can be held; `None` once admission closed.
    pub(super) async fn reserve_result(
        &self,
        tool: &ToolDescriptor,
    ) -> Option<OwnedSemaphorePermit> {
        let bytes = match tool.signature().map(agent::ToolSignature::body) {
            Some(BodyKind::None) => MAX_RESULT_FIELDS * MAX_RESULT_FIELD_TEXT_BYTES,
            Some(BodyKind::Text) | None => MAX_RESULT_BYTES,
        };
        let bytes = u32::try_from(bytes).ok()?;
        tokio::select! {
            biased;
            () = self.token.cancelled() => None,
            permit = Arc::clone(&self.result_bytes).acquire_many_owned(bytes) => permit.ok(),
        }
    }

    /// Frees what a finished child reserved past the size of its result.
    pub(super) fn trim(
        mut held: OwnedSemaphorePermit,
        result: Option<&ScriptResult>,
    ) -> Option<OwnedSemaphorePermit> {
        let result = result?;
        let body = match result.body() {
            Some(ResultBody::Text(text)) => text.len(),
            Some(ResultBody::Blob(_)) | None => 0,
        };
        let bytes = body + result.fields().len() * MAX_RESULT_FIELD_TEXT_BYTES;
        held.split(bytes.min(held.num_permits()))
    }

    pub(super) fn read_admitted(&self) {
        self.reads_admitted.fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn delivered(&self) -> u32 {
        self.delivered.load(Ordering::SeqCst)
    }

    pub(super) fn unconsumed_reads(&self) -> u32 {
        self.reads_admitted
            .load(Ordering::SeqCst)
            .saturating_sub(self.reads_delivered.load(Ordering::SeqCst))
    }

    /// The future behind a ticket: counts the delivery and frees its result memory.
    pub(super) fn delivery(
        &self,
        id: ToolCallId,
        receiver: oneshot::Receiver<Delivery>,
        read: bool,
    ) -> BoxFuture<'static, SubCallOutcome> {
        let delivered = Arc::clone(&self.delivered);
        let reads = read.then(|| Arc::clone(&self.reads_delivered));
        Box::pin(async move {
            let Ok(Delivery { outcome, held }) = receiver.await else {
                return SubCallOutcome::new(
                    id,
                    SubCallStatus::Interrupted,
                    None,
                    None,
                    "the call did not close; its effects are uncertain",
                );
            };
            delivered.fetch_add(1, Ordering::SeqCst);
            if let Some(reads) = reads {
                reads.fetch_add(1, Ordering::SeqCst);
            }
            drop(held);
            outcome
        })
    }
}

impl SubCalls for Intake {
    fn submit<'a>(
        &'a self,
        request: SubCallRequest,
    ) -> BoxFuture<'a, Result<SubCallTicket, agent::Error>> {
        Box::pin(async move {
            if self.token.is_cancelled() {
                return Err(closed());
            }
            let too_many = || invalid("too many calls pending, await in smaller batches");
            let bytes = u32::try_from(request.args().as_str().len() + ENTRY_OVERHEAD)
                .map_err(|_overflow| too_many())?;
            let reservation = Arc::clone(&self.pending_bytes)
                .try_acquire_many_owned(bytes)
                .map_err(|_exhausted| too_many())?;
            let (reply, result) = oneshot::channel();
            self.send
                .send(Request {
                    request,
                    reply,
                    reservation,
                })
                .map_err(|_closed| closed())?;
            tokio::select! {
                biased;
                reply = result => reply.map_err(|_dropped| closed())?,
                () = self.token.cancelled() => Err(closed()),
            }
        })
    }

    fn cancel_all(&self, reason: CancelReason) {
        match reason {
            CancelReason::ScriptEnded => self.abort(AbortReason::Ended, ""),
            CancelReason::ScriptFailed => self.abort(AbortReason::Failed, ""),
            CancelReason::ParentAbort => self.abort(AbortReason::Failed, "script aborted"),
            CancelReason::Halt => self.abort(AbortReason::Halt, "turn ended"),
        }
    }
}

pub(super) fn closed() -> agent::Error {
    agent::Error::new(agent::ErrorKind::Cancelled, "script admission is closed")
}

pub(super) fn invalid(text: impl Into<String>) -> agent::Error {
    agent::Error::new(agent::ErrorKind::InvalidRequest, text.into())
}
