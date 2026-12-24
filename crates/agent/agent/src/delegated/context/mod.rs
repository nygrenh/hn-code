//! Everything one script invocation may use.
use crate::prelude::*;

use id_base::{SessionId, ToolCallId};
use runtime_base::CancellationToken;
use std::fmt;

use super::{
    BranchReads, CallableSet, ScriptOutput, ScriptProposals, ScriptStore, ScriptWork, SubCalls,
};
use super::{ScriptOptions, ScriptSource};

/// The ports of one script invocation; a passive bundle of handles.
#[derive(Clone, Copy)]
pub struct ScriptPorts<'a> {
    /// Starts governed child calls.
    pub sub_calls: &'a dyn SubCalls,
    /// Reads granted outputs.
    pub reads: &'a dyn BranchReads,
    /// The per-branch store, buffered.
    pub store: &'a dyn ScriptStore,
    /// Bounded printed output.
    pub output: &'a dyn ScriptOutput,
    /// Takes a plan; `None` in a mode that has none.
    pub proposals: Option<&'a dyn ScriptProposals>,
    /// The script's files; `None` when scripts have no file access.
    pub files: Option<&'a dyn ScriptFiles>,
    /// Told when the script works and when it only waits.
    pub work: &'a dyn ScriptWork,
}

/// Everything one delegated invocation may use. Built by the engine per call.
///
/// Project files are read through [`ScriptFiles`], which cannot change them.
/// Holds no workspace, executor, blocking pool, blob sink, session event
/// writer or approval capability.
#[derive(Clone)]
pub struct ScriptContext<'a> {
    session_id: SessionId,
    call_id: ToolCallId,
    source: ScriptSource,
    options: ScriptOptions,
    callables: CallableSet,
    ports: ScriptPorts<'a>,
    cancellation: CancellationToken,
}

impl<'a> ScriptContext<'a> {
    /// Bundles the context for one invocation.
    pub fn new(
        session_id: SessionId,
        call_id: ToolCallId,
        source: ScriptSource,
        options: ScriptOptions,
        callables: CallableSet,
        ports: ScriptPorts<'a>,
        cancellation: CancellationToken,
    ) -> Self {
        Self {
            session_id,
            call_id,
            source,
            options,
            callables,
            ports,
            cancellation,
        }
    }

    /// Returns the session this call belongs to.
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the parent call's identity.
    pub const fn call_id(&self) -> ToolCallId {
        self.call_id
    }

    /// Returns the validated source.
    pub const fn source(&self) -> &ScriptSource {
        &self.source
    }

    /// Returns the validated options.
    pub const fn options(&self) -> ScriptOptions {
        self.options
    }

    /// Returns the immutable callable declarations.
    pub const fn callables(&self) -> &CallableSet {
        &self.callables
    }

    /// Returns the child-call port.
    pub const fn sub_calls(&self) -> &'a dyn SubCalls {
        self.ports.sub_calls
    }

    /// Returns the granted-output reader.
    pub const fn reads(&self) -> &'a dyn BranchReads {
        self.ports.reads
    }

    /// Returns the buffered store.
    pub const fn store(&self) -> &'a dyn ScriptStore {
        self.ports.store
    }

    /// Returns the printed-output sink.
    pub const fn output(&self) -> &'a dyn ScriptOutput {
        self.ports.output
    }

    /// Returns the port that takes a plan; `None` in a mode that has none.
    pub const fn proposals(&self) -> Option<&'a dyn ScriptProposals> {
        self.ports.proposals
    }

    /// Returns the script's files; `None` when scripts have no file access.
    pub const fn files(&self) -> Option<&'a dyn ScriptFiles> {
        self.ports.files
    }

    /// Returns the port that is told when the script only waits.
    pub const fn work(&self) -> &'a dyn ScriptWork {
        self.ports.work
    }

    /// Returns the token that fires on Stop, abort or budget end.
    pub const fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }
}

impl fmt::Debug for ScriptContext<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScriptContext")
            .field("session_id", &self.session_id)
            .field("call_id", &self.call_id)
            .field("source", &self.source)
            .field("options", &self.options)
            .field("callables", &self.callables.descriptors().len())
            .field("proposals", &self.ports.proposals.is_some())
            .field("files", &self.ports.files.map(ScriptFiles::folders))
            .field("cancellation", &self.cancellation)
            .finish_non_exhaustive()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ScriptPorts<'static>>();
    assert_send_sync::<ScriptContext<'static>>();
};
