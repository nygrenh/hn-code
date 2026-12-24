//! Ports a tool reaches the world through.
use crate::prelude::*;

use base::BoxFuture;
use exec::{CommandEnvironment, CommandExecutor, OutputProgress, OutputSpool};
use folder::WorkspaceHandle;
use id_base::{SessionId, ToolCallId};
use integrity_base::BlobDigest;
use runtime_base::{BlockingPool, CancellationToken};
use std::{fmt, path::Path, sync::Arc, time::Instant};

const MAX_BLOB_BYTES: u64 = 64 * 1024 * 1024;
const MIN_MEDIA_TYPE_BYTES: usize = 3;
const MAX_MEDIA_TYPE_BYTES: usize = 127;

/// A stored blob, as a tool reports it. The actor converts it for events.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BlobRef {
    digest: BlobDigest,
    size: u64,
    media_type: String,
}

impl BlobRef {
    /// Validates a reference.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Blobs`] when `size` exceeds the blob bound, or
    /// `media_type` is not `type/subtype` within its bounds. No side effects.
    pub fn try_new(
        digest: BlobDigest,
        size: u64,
        media_type: impl Into<String>,
    ) -> Result<Self, Error> {
        let media_type = media_type.into();
        if size > MAX_BLOB_BYTES {
            return Err(agent_err!(Blobs, "blob is too large"));
        }
        if !valid_media_type(&media_type) {
            return Err(agent_err!(Blobs, "blob media type is invalid"));
        }
        Ok(Self {
            digest,
            size,
            media_type,
        })
    }

    /// Returns the content digest.
    pub const fn digest(&self) -> &BlobDigest {
        &self.digest
    }

    /// Returns the size in bytes.
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Returns the media type.
    pub fn media_type(&self) -> &str {
        &self.media_type
    }
}

fn valid_media_type(value: &str) -> bool {
    (MIN_MEDIA_TYPE_BYTES..=MAX_MEDIA_TYPE_BYTES).contains(&value.len())
        && value
            .split_once('/')
            .is_some_and(|(kind, subtype)| valid_media_token(kind) && valid_media_token(subtype))
}

fn valid_media_token(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// Stores tool output as session blobs. Open and object-safe. Callers own deadlines.
pub trait BlobSink: Send + Sync {
    /// Stores `bytes` and returns their reference.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Blobs`] on a storage failure or a broken bound.
    /// Dropping the future at any point leaves at most an unreferenced blob.
    fn put<'a>(
        &'a self,
        media_type: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<BlobRef, Error>>;
}

/// The session-wide ports every tool call shares; a passive bundle of handles.
///
/// `workspace` is shared ownership because its blocking methods run on
/// `blocking`, whose jobs must own what they use.
#[derive(Clone)]
pub struct ToolPorts<'a> {
    /// Confined, blocking file access to the project folder.
    pub workspace: Arc<dyn WorkspaceHandle>,
    /// Where blocking workspace work runs.
    pub blocking: &'a BlockingPool,
    /// Runs processes in the project folder.
    pub executor: &'a dyn CommandExecutor,
    /// Stores tool output as session blobs.
    pub blobs: &'a dyn BlobSink,
    /// Owns physical work until it ends, even when a call's future is dropped.
    pub operations: &'a dyn OperationSupervisor,
    /// What the calling script's branch has seen; `None` when the model calls the tool itself.
    pub ledger: Option<&'a dyn ReadLedger>,
    /// The session's scratch folder; `None` when the session has none.
    pub scratch: Option<&'a Path>,
}

impl fmt::Debug for ToolPorts<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolPorts")
            .field("root", &self.workspace.root())
            .field("ledger", &self.ledger.is_some())
            .field("scratch", &self.scratch)
            .finish_non_exhaustive()
    }
}

/// Everything one tool invocation may use. Built by the engine per call.
///
/// Physical work is registered through [`Self::begin_operation`] so the
/// master-owned supervisor outlives the invocation future. The spool and progress sink belong to this call: the spool keeps the full
/// process output until the completion record commits; progress is ephemeral.
#[derive(Clone)]
pub struct ToolContext<'a> {
    session_id: SessionId,
    call_id: ToolCallId,
    ports: ToolPorts<'a>,
    spool: &'a dyn OutputSpool,
    progress: &'a dyn OutputProgress,
    cancellation: CancellationToken,
    deadline: Instant,
    environment: CommandEnvironment,
}

impl<'a> ToolContext<'a> {
    /// Bundles the ports for one invocation.
    pub fn new(
        session_id: SessionId,
        call_id: ToolCallId,
        ports: ToolPorts<'a>,
        spool: &'a dyn OutputSpool,
        progress: &'a dyn OutputProgress,
        cancellation: CancellationToken,
        deadline: Instant,
    ) -> Self {
        Self {
            session_id,
            call_id,
            ports,
            spool,
            progress,
            cancellation,
            deadline,
            environment: CommandEnvironment::default(),
        }
    }

    /// Runs this call's commands in `environment` instead of the baseline.
    #[must_use]
    pub fn with_environment(mut self, environment: CommandEnvironment) -> Self {
        self.environment = environment;
        self
    }

    /// Returns the session this call belongs to.
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the call this context belongs to.
    pub const fn call_id(&self) -> ToolCallId {
        self.call_id
    }

    /// Returns the confined workspace. Its methods block: run them on [`Self::blocking`].
    pub const fn workspace(&self) -> &Arc<dyn WorkspaceHandle> {
        &self.ports.workspace
    }

    /// Returns the pool for blocking work.
    pub const fn blocking(&self) -> &'a BlockingPool {
        self.ports.blocking
    }

    /// Returns the process executor, bound to this call's supervisor and environment.
    pub fn executor(&self) -> CallExecutor<'a> {
        CallExecutor::new(
            self.ports.executor,
            self.ports.operations.closed_notice(self.call_id),
            self.environment.clone(),
            self.ports.scratch,
        )
    }

    /// Returns the environment this call was admitted with.
    pub const fn environment(&self) -> &CommandEnvironment {
        &self.environment
    }

    /// Returns the blob port.
    pub const fn blobs(&self) -> &'a dyn BlobSink {
        self.ports.blobs
    }

    /// Returns this call's full-output spool.
    pub const fn spool(&self) -> &'a dyn OutputSpool {
        self.spool
    }

    /// Returns this call's live output sink.
    pub const fn progress(&self) -> &'a dyn OutputProgress {
        self.progress
    }

    /// Returns what the calling script's branch has seen; `None` when the model made this call.
    pub const fn ledger(&self) -> Option<&'a dyn ReadLedger> {
        self.ports.ledger
    }

    /// Returns the session's scratch folder, when it has one.
    pub const fn scratch(&self) -> Option<&'a Path> {
        self.ports.scratch
    }

    /// Returns the operation supervisor.
    pub const fn operations(&self) -> &'a dyn OperationSupervisor {
        self.ports.operations
    }

    /// Registers physical work of this call before it launches.
    ///
    /// Move the guard into the blocking job or process owner, call
    /// [`OperationGuard::enter`] first thing there, and finish it when the
    /// work returns.
    ///
    /// # Errors
    ///
    /// As [`OperationSupervisor::begin`].
    pub fn begin_operation(
        &self,
        kind: OperationKind,
        task: &'static str,
    ) -> Result<OperationGuard, Error> {
        self.ports.operations.begin(OperationRequest {
            call_id: self.call_id,
            kind,
            task,
            cancellation: self.cancellation.clone(),
            deadline: self.deadline,
        })
    }

    /// Returns the token that fires on Stop.
    pub const fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    /// Returns when this execution must end.
    pub const fn deadline(&self) -> Instant {
        self.deadline
    }
}

impl fmt::Debug for ToolContext<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolContext")
            .field("session_id", &self.session_id)
            .field("call_id", &self.call_id)
            .field("ports", &self.ports)
            .field("cancellation", &self.cancellation)
            .field("deadline", &self.deadline)
            .field("environment", &self.environment)
            .finish_non_exhaustive()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn BlobSink>();
    assert_send_sync::<ToolPorts<'static>>();
    assert_send_sync::<ToolContext<'static>>();
};
