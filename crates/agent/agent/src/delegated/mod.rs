//! The delegated invocation port: one tool, `run_script`, that runs a script
//! whose calls re-enter the engine as governed children.
//!
//! [`DelegatedTool`] is separate from [`crate::Tool`]. A script reaches the
//! world only through [`SubCalls`], and files through [`crate::ScriptFiles`],
//! which cannot change the project. The context has no workspace, executor,
//! blocking pool, blob sink, session event writer or approval capability.
use crate::prelude::*;

use base::BoxFuture;

pub use callable::CallableSet;
pub use calls::{
    CallIdPrefix, CallQuery, CallRow, CallState, CaptureState, FORM_HEAD, FORM_LINE, KEPT_PREFIX,
    KeptCall, KeptResult, OutputCapture,
};
pub use compose::{Dispatch, ToolComposition};
pub use context::{ScriptContext, ScriptPorts};
pub use data::{
    BranchReads, ByteRange, MAX_RANGE_BYTES, MAX_STORE_KEY_BYTES, MAX_STORE_VALUE_BYTES,
    OutputWrite, RangeRead, ScriptOutput, ScriptProposals, ScriptStore, StoreKey, StoreOp,
    StoreValue,
};
pub use report::ScriptReport;
pub use source::{
    MAX_SCRIPT_OUTPUT_BYTES, MAX_SCRIPT_SOURCE_BYTES, MAX_SCRIPT_TIMEOUT, ScriptOptions,
    ScriptSource,
};
pub use subcalls::{
    CancelReason, CorrelationKey, SourceSpan, SubCallOutcome, SubCallRequest, SubCallStatus,
    SubCallTicket, SubCalls,
};
pub use work::{Hold, ScriptWork};

mod callable;
mod calls;
mod compose;
mod context;
mod data;
mod report;
mod source;
mod subcalls;
mod work;

/// An executable capability that runs a script. Open and object-safe.
///
/// The engine validates the source and provider arguments before invoking;
/// the tool never sees raw provider JSON.
pub trait DelegatedTool: Send + Sync {
    /// Returns the fixed provider descriptor; its class is
    /// [`crate::ToolClass::Delegated`] and its name [`crate::RUN_SCRIPT_NAME`].
    fn descriptor(&self) -> &ToolDescriptor;

    /// Returns the system prompt text that teaches scripts to call `callables`.
    ///
    /// Deterministic: equal sets give identical bytes. The default is empty,
    /// for a tool whose descriptor says everything.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when the set cannot be rendered. No side effects.
    fn prompt_fragment(&self, callables: &CallableSet) -> Result<String, Error> {
        let _unused = callables;
        Ok(String::new())
    }

    /// Runs one validated script.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] only for a failure the model cannot act on. A
    /// script that fails, times out or is cancelled is an `Ok` [`ToolOutcome`].
    ///
    /// # Deadlines and cancellation
    ///
    /// Only the turn budget bounds the call, enforced by the engine through
    /// [`ScriptContext::cancellation`] and by dropping the future. On either
    /// the implementation calls [`SubCalls::cancel_all`], stops its helper and
    /// joins it; nothing may be detached. Children close before the parent.
    ///
    /// # Panics
    ///
    /// Implementations must not panic on script-controlled input.
    fn invoke<'a>(
        &'a self,
        context: ScriptContext<'a>,
    ) -> BoxFuture<'a, Result<ToolOutcome, Error>>;
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn DelegatedTool>();
};
