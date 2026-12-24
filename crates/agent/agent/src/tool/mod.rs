use crate::prelude::*;

use base::BoxFuture;
use std::{fmt, sync::Arc, time::Duration};

pub use context::{BlobRef, BlobSink, ToolContext, ToolPorts};
pub use descriptor::{
    Effect, EffectSet, OutputKind, RUN_SCRIPT_NAME, ToolClass, ToolDeadlines, ToolDescriptor,
};
pub use executor::CallExecutor;
pub use operation::{
    Entry, OperationEnd, OperationGuard, OperationKind, OperationLedger, OperationRecord,
    OperationRequest, OperationSupervisor,
};
pub use outcome::{
    MAX_TOOL_ERROR_MESSAGE_BYTES, MAX_TOOL_PREVIEW_BYTES, MAX_TOOL_SUMMARY_BYTES, ToolOutcome,
    ToolStatus,
};
pub use result::{
    FieldValue, MAX_RESULT_FIELD_NAME_BYTES, MAX_RESULT_FIELD_TEXT_BYTES, MAX_RESULT_FIELDS,
    MAX_RESULT_INLINE_BYTES, MAX_RESULT_LIST_ITEMS, MAX_RESULT_REASON_BYTES,
    MAX_RESULT_STRUCTURE_BYTES, OutputHandle, RawOutput, Records, ResultBody, ScriptResult,
    Truncation,
};
pub use signature::{
    BodyKind, FieldDecl, FieldType, ItemType, MAX_SIGNATURE_FIELDS, Presence, RecordDecl,
    ToolSignature,
};
pub use subject::PolicySubject;

mod context;
mod descriptor;
mod executor;
mod operation;
mod outcome;
mod result;
mod signature;
mod subject;

const MAX_TOOL_NAME_BYTES: usize = 64;

/// Largest accepted argument text of one tool call, in bytes.
pub const MAX_TOOL_ARGS_BYTES: usize = 8 * 1024 * 1024;

// The largest script fits however a provider escapes it: one byte takes at most six.
const _: () = assert!(MAX_TOOL_ARGS_BYTES > 6 * crate::MAX_SCRIPT_SOURCE_BYTES + 1024);

/// A validated tool name.
#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ToolName(String);

impl ToolName {
    /// Validates a name.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `name` is empty or exceeds
    /// the `ToolCallRequested.tool_name` bound. No side effects.
    pub fn try_new(name: impl Into<String>) -> Result<Self, Error> {
        let name = name.into();
        if name.is_empty() || name.len() > MAX_TOOL_NAME_BYTES {
            return Err(agent_err!(InvalidRequest, "tool name is invalid"));
        }
        Ok(Self(name))
    }

    /// Borrows the name text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for ToolName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ToolName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, formatter)
    }
}

impl fmt::Display for ToolName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

/// The JSON argument text of one call, exact as given unless [`Tool::prepare`] rewrote it.
///
/// The text is not parsed here and may be empty or invalid; each tool decides.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct ToolArgs(String);

impl ToolArgs {
    /// Checks the size bound.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when `json` exceeds
    /// [`MAX_TOOL_ARGS_BYTES`]. No side effects.
    pub fn try_new(json: impl Into<String>) -> Result<Self, Error> {
        let json = json.into();
        if json.len() > MAX_TOOL_ARGS_BYTES {
            return Err(agent_err!(InvalidRequest, "tool arguments are too large"));
        }
        Ok(Self(json))
    }

    /// Borrows the JSON text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for ToolArgs {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ToolArgs {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolArgs")
            .field("bytes", &self.0.len())
            .finish()
    }
}

/// A call as [`Tool::prepare`] leaves it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Prepared {
    /// The one form of the arguments that is used from here on.
    pub args: ToolArgs,
    /// What the call would change, for whoever is asked to approve it. `None` when that is
    /// not known before it runs.
    pub diff: Option<StructuredDiff>,
}

impl From<ToolArgs> for Prepared {
    fn from(args: ToolArgs) -> Self {
        Self { args, diff: None }
    }
}

/// An executable capability. Open and object-safe: MCP adapters implement it too.
pub trait Tool: Send + Sync {
    /// Returns what the tool is and which effects it has.
    fn descriptor(&self) -> &ToolDescriptor;

    /// Runs one permitted call.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] only for a failure the model cannot act on. A
    /// failed, timed-out or cancelled execution is an `Ok` [`ToolOutcome`], so
    /// the model sees it and the turn continues.
    ///
    /// # Deadlines and cancellation
    ///
    /// The tool honours [`ToolContext::deadline`] and
    /// [`ToolContext::cancellation`] and reports them through [`ToolOutcome`].
    /// Dropping the future is the hard stop; nothing may be detached from it.
    /// Workspace effects may be partial on any path, so the caller records the
    /// call as possibly effectful.
    ///
    /// # Panics
    ///
    /// Implementations must not panic on model-supplied arguments.
    fn invoke<'a>(
        &'a self,
        context: ToolContext<'a>,
        args: ToolArgs,
    ) -> BoxFuture<'a, Result<ToolOutcome, Error>>;

    /// Rewrites `args` to the one form that policy, the record, clients and
    /// [`Self::invoke`] see, so that spellings of the same call are not told apart.
    ///
    /// It runs before policy decides and may only read the workspace. The default
    /// changes nothing and proposes no diff.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidRequest`] when the call could not run as asked, or
    /// [`ErrorKind::Internal`] when that could not be checked. The text is shown to the model.
    ///
    /// # Deadlines and cancellation
    ///
    /// The implementation bounds its wait. Dropping the future has no effect on the workspace.
    fn prepare<'a>(
        &'a self,
        ports: ToolPorts<'a>,
        args: ToolArgs,
    ) -> BoxFuture<'a, Result<Prepared, Error>> {
        let _unused = ports;
        Box::pin(std::future::ready(Ok(Prepared::from(args))))
    }

    /// Derives what allow-rules match from `args`. Pure; never fails.
    ///
    /// Malformed arguments give [`PolicySubject::opaque`], so only rules that
    /// match any arguments apply. The default is opaque.
    fn policy_subject(&self, args: &ToolArgs) -> PolicySubject {
        let _unused = args;
        PolicySubject::opaque()
    }

    /// Returns the deadline `args` ask for, already clamped to
    /// [`ToolDeadlines::max_deadline`]. Pure; never fails.
    ///
    /// `None` (the default, and for malformed arguments) means
    /// [`ToolDeadlines::default_deadline`].
    fn requested_deadline(&self, args: &ToolArgs) -> Option<Duration> {
        let _unused = args;
        None
    }
}

/// The authoritative set of tools; the engine dispatches only through it.
///
/// Open and object-safe, so an MCP source can implement it.
pub trait ToolRegistry: Send + Sync {
    /// Returns every tool's descriptor. Mode policy filters these.
    fn descriptors(&self) -> &[ToolDescriptor];

    /// Finds a tool by name.
    fn get(&self, name: &str) -> Option<&dyn Tool>;
}

/// A [`ToolRegistry`] over a fixed list of tools.
pub struct StaticToolRegistry {
    tools: Vec<Arc<dyn Tool>>,
    descriptors: Vec<ToolDescriptor>,
}

impl StaticToolRegistry {
    /// Creates a registry with no tools.
    pub const fn empty() -> Self {
        Self {
            tools: Vec::new(),
            descriptors: Vec::new(),
        }
    }

    /// Creates a registry over `tools`, in the given order.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidRequest`] when two tools share a name, a
    /// descriptor is delegated-class, or a tool is named `run_script`: the
    /// native registry holds ordinary tools only. No side effects.
    pub fn try_new(tools: Vec<Arc<dyn Tool>>) -> Result<Self, Error> {
        let descriptors: Vec<ToolDescriptor> =
            tools.iter().map(|tool| tool.descriptor().clone()).collect();
        let delegated = descriptors.iter().any(|descriptor| {
            descriptor.class() != ToolClass::Native || descriptor.name().as_str() == RUN_SCRIPT_NAME
        });
        if delegated {
            return Err(agent_err!(
                InvalidRequest,
                "native registry cannot hold a delegated tool"
            ));
        }
        for (index, descriptor) in descriptors.iter().enumerate() {
            let mut earlier = descriptors.iter().take(index);
            if earlier.any(|other| other.name() == descriptor.name()) {
                return Err(agent_err!(InvalidRequest, "two tools share a name"));
            }
        }
        Ok(Self { tools, descriptors })
    }
}

impl ToolRegistry for StaticToolRegistry {
    fn descriptors(&self) -> &[ToolDescriptor] {
        &self.descriptors
    }

    fn get(&self, name: &str) -> Option<&dyn Tool> {
        let tool = self
            .tools
            .iter()
            .find(|tool| tool.descriptor().name().as_str() == name)?;
        Some(tool.as_ref())
    }
}

impl fmt::Debug for StaticToolRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StaticToolRegistry")
            .field("descriptors", &self.descriptors)
            .finish()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn Tool>();
    assert_send_sync::<dyn ToolRegistry>();
    assert_send_sync::<StaticToolRegistry>();
};
