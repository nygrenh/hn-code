//! The concurrent port through which a script starts governed child calls.
use crate::prelude::*;

use base::BoxFuture;
use id_base::ToolCallId;
use std::fmt;

/// An advisory byte range of the call in the script source.
///
/// Never an identity; the engine may record it as a line hint only.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SourceSpan {
    start: u32,
    end: u32,
}

impl SourceSpan {
    /// Validates the range.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `end < start`. No side effects.
    pub fn try_new(start: u32, end: u32) -> Result<Self, Error> {
        if end < start {
            return Err(agent_err!(InvalidRequest, "source span is invalid"));
        }
        Ok(Self { start, end })
    }

    /// Returns the first byte offset.
    pub const fn start(self) -> u32 {
        self.start
    }

    /// Returns the offset one past the last byte.
    pub const fn end(self) -> u32 {
        self.end
    }
}

/// An invocation-local key the adapter chooses to match a ticket to its intent.
///
/// Never persisted; not unique across invocations.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CorrelationKey(u64);

impl CorrelationKey {
    /// Wraps `key`.
    pub const fn new(key: u64) -> Self {
        Self(key)
    }

    /// Returns the key.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// One child call a script asks for.
#[derive(Clone, Eq, PartialEq)]
pub struct SubCallRequest {
    name: ToolName,
    args: ToolArgs,
    span: Option<SourceSpan>,
    key: CorrelationKey,
}

impl SubCallRequest {
    /// Bundles a request; `name` is looked up exactly, `args` are bound by the engine.
    pub const fn new(
        name: ToolName,
        args: ToolArgs,
        span: Option<SourceSpan>,
        key: CorrelationKey,
    ) -> Self {
        Self {
            name,
            args,
            span,
            key,
        }
    }

    /// Returns the exact tool name.
    pub const fn name(&self) -> &ToolName {
        &self.name
    }

    /// Returns the exact argument bytes.
    pub const fn args(&self) -> &ToolArgs {
        &self.args
    }

    /// Returns the advisory source location.
    pub const fn span(&self) -> Option<SourceSpan> {
        self.span
    }

    /// Returns the invocation-local correlation key.
    pub const fn key(&self) -> CorrelationKey {
        self.key
    }
}

impl fmt::Debug for SubCallRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SubCallRequest")
            .field("name", &self.name)
            .field("args", &self.args)
            .field("span", &self.span)
            .field("key", &self.key)
            .finish()
    }
}

/// How a child ended, as the engine committed it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SubCallStatus {
    /// The tool did what was asked.
    Ok,
    /// The tool failed.
    Error,
    /// Refused by dispatch or mode policy; never started.
    NotPermitted,
    /// The user denied the approval.
    Denied,
    /// The approval timed out.
    ApprovalTimedOut,
    /// The tool's deadline expired.
    TimedOut,
    /// Cancelled before or during execution.
    Cancelled,
    /// Closed by an interruption of the turn.
    Interrupted,
    /// The project folder stayed busy; never started.
    WorkspaceBusy,
    /// A shared resource stayed busy; never started.
    ResourceBusy,
    /// The project's command environment changed while it waited; never started.
    EnvironmentChanged,
}

/// The committed end of one child.
#[derive(Clone, Eq, PartialEq)]
pub struct SubCallOutcome {
    call_id: ToolCallId,
    status: SubCallStatus,
    result: Option<ScriptResult>,
    output_ref: Option<OutputHandle>,
    diagnostic: String,
}

impl SubCallOutcome {
    /// Largest [`Self::diagnostic`], in bytes.
    pub const MAX_DIAGNOSTIC_BYTES: usize = 1024;

    /// Bundles an outcome; `diagnostic` is cut at [`Self::MAX_DIAGNOSTIC_BYTES`].
    pub fn new(
        call_id: ToolCallId,
        status: SubCallStatus,
        result: Option<ScriptResult>,
        output_ref: Option<OutputHandle>,
        diagnostic: impl Into<String>,
    ) -> Self {
        let mut diagnostic = diagnostic.into();
        if diagnostic.len() > Self::MAX_DIAGNOSTIC_BYTES {
            let mut end = Self::MAX_DIAGNOSTIC_BYTES;
            while !diagnostic.is_char_boundary(end) {
                end -= 1;
            }
            diagnostic.truncate(end);
        }
        Self {
            call_id,
            status,
            result,
            output_ref,
            diagnostic,
        }
    }

    /// Returns the committed child identity.
    pub const fn call_id(&self) -> ToolCallId {
        self.call_id
    }

    /// Returns how the child ended.
    pub const fn status(&self) -> SubCallStatus {
        self.status
    }

    /// Returns the typed data, absent when nothing ran or the tool built none.
    pub const fn result(&self) -> Option<&ScriptResult> {
        self.result.as_ref()
    }

    /// Returns the authorized handle to the call's full output, if retained.
    pub const fn output_ref(&self) -> Option<OutputHandle> {
        self.output_ref
    }

    /// Returns a bounded, safe human message; empty on success.
    pub fn diagnostic(&self) -> &str {
        &self.diagnostic
    }
}

impl fmt::Debug for SubCallOutcome {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SubCallOutcome")
            .field("call_id", &self.call_id)
            .field("status", &self.status)
            .field("result", &self.result)
            .field("output_ref", &self.output_ref)
            .field("diagnostic_bytes", &self.diagnostic.len())
            .finish()
    }
}

/// Proof that `Requested` is durable for one child, and the way to await its end.
///
/// Dropping a ticket does not cancel the child; use [`SubCalls::cancel_all`].
pub struct SubCallTicket {
    call_id: ToolCallId,
    ordinal: u32,
    key: CorrelationKey,
    outcome: BoxFuture<'static, SubCallOutcome>,
}

impl SubCallTicket {
    /// Bundles a ticket. Engine use only.
    pub fn new(
        call_id: ToolCallId,
        ordinal: u32,
        key: CorrelationKey,
        outcome: BoxFuture<'static, SubCallOutcome>,
    ) -> Self {
        Self {
            call_id,
            ordinal,
            key,
            outcome,
        }
    }

    /// Returns the committed child identity.
    pub const fn call_id(&self) -> ToolCallId {
        self.call_id
    }

    /// Returns the parent-relative child ordinal assigned at `Requested`.
    pub const fn ordinal(&self) -> u32 {
        self.ordinal
    }

    /// Returns the key of the request this ticket answers.
    pub const fn key(&self) -> CorrelationKey {
        self.key
    }

    /// Returns the future of the child's committed end.
    ///
    /// It always resolves: a child the engine could not finish resolves as
    /// [`SubCallStatus::Interrupted`]. Dropping it leaves the child running.
    /// Poll all open tickets concurrently: an undelivered result holds back
    /// children waiting for result memory.
    pub fn outcome(self) -> BoxFuture<'static, SubCallOutcome> {
        self.outcome
    }
}

impl fmt::Debug for SubCallTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SubCallTicket")
            .field("call_id", &self.call_id)
            .field("ordinal", &self.ordinal)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// Why a script's open children are cancelled.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CancelReason {
    /// The script finished; unconsumed reads are cancelled.
    ScriptEnded,
    /// The script failed or hit a limit.
    ScriptFailed,
    /// The parent aborted (denial, approval timeout, helper fault).
    ParentAbort,
    /// The turn was stopped or its budget ended.
    Halt,
}

/// The concurrent child-call port. Open and object-safe.
///
/// Many children may be open at once; there is no in-flight cap. The engine
/// admits serially, so ordinals are contiguous in admission order.
pub trait SubCalls: Send + Sync {
    /// Admits one child and resolves when its `Requested` fact is durable.
    ///
    /// A request the engine refuses by policy still yields a ticket whose
    /// outcome is `NotPermitted`; there is no approval or execution then.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Cancelled`] once admission is cut (abort latch,
    /// Stop) and [`ErrorKind::InvalidRequest`] when the request cannot be
    /// represented or the pending-intent byte budget is exhausted; the latter
    /// is catchable in the script. No child exists after an error.
    ///
    /// # Cancellation
    ///
    /// Dropping the future before it resolves may leave a durable child whose
    /// ticket is lost; its outcome is then discarded and counted undelivered.
    fn submit<'a>(&'a self, request: SubCallRequest)
    -> BoxFuture<'a, Result<SubCallTicket, Error>>;

    /// Cuts admission and cancels every open child. Idempotent; the first
    /// reason is kept. Returns without waiting; outcomes arrive on tickets.
    fn cancel_all(&self, reason: CancelReason);
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    const fn assert_send<T: Send>() {}
    assert_send_sync::<dyn SubCalls>();
    assert_send_sync::<SubCallRequest>();
    assert_send_sync::<SubCallOutcome>();
    assert_send::<SubCallTicket>();
};
