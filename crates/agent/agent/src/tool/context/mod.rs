//! Ports a tool reaches the world through. Skeletons until P4 fills them.
use crate::prelude::*;

use base::BoxFuture;
use id_base::SessionId;
use integrity_base::BlobDigest;
use runtime_base::CancellationToken;
use std::{fmt, path::Path, time::Instant};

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

/// The result of a bounded file read.
#[derive(Clone, Eq, PartialEq)]
pub struct BoundedRead {
    /// The bytes read, at most the requested limit.
    pub bytes: Vec<u8>,
    /// Whether the file continues past `bytes`.
    pub truncated: bool,
}

impl fmt::Debug for BoundedRead {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BoundedRead")
            .field("bytes", &self.bytes.len())
            .field("truncated", &self.truncated)
            .finish()
    }
}

/// File access confined to one session's worktree.
///
/// Open and object-safe. Implementations normalize paths, refuse symlink
/// escapes and run file I/O on the blocking pool. Dropping a returned future
/// stops waiting; an operation already on the pool may still complete. Callers
/// own deadlines.
pub trait WorkspaceHandle: Send + Sync {
    /// Returns the confined root directory.
    fn root(&self) -> &Path;

    /// Reads at most `limit` bytes of the file at `path`, relative to the root.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Workspace`] for a path outside the root or an I/O
    /// failure. No side effects.
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        limit: u64,
    ) -> BoxFuture<'a, Result<BoundedRead, Error>>;

    /// Replaces the file at `path`, relative to the root.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Workspace`] for a path outside the root or an I/O
    /// failure. The file holds either its old or its new contents afterwards.
    fn write_file<'a>(
        &'a self,
        path: &'a Path,
        contents: &'a [u8],
    ) -> BoxFuture<'a, Result<(), Error>>;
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

/// Receives live tool output. Open and object-safe.
pub trait ToolProgress: Send + Sync {
    /// Offers a chunk of output to live viewers.
    ///
    /// Never blocks and cannot fail: output is ephemeral and may be dropped,
    /// so the outcome must not depend on it.
    fn output(&self, chunk: &str);
}

/// Everything one tool invocation may use. Built by the engine per call.
///
/// A process-running tool holds its executor itself and runs it in
/// [`WorkspaceHandle::root`].
#[derive(Clone)]
pub struct ToolContext<'a> {
    session_id: SessionId,
    workspace: &'a dyn WorkspaceHandle,
    blobs: &'a dyn BlobSink,
    progress: &'a dyn ToolProgress,
    cancellation: CancellationToken,
    deadline: Instant,
}

impl<'a> ToolContext<'a> {
    /// Bundles the ports for one invocation.
    pub fn new(
        session_id: SessionId,
        workspace: &'a dyn WorkspaceHandle,
        blobs: &'a dyn BlobSink,
        progress: &'a dyn ToolProgress,
        cancellation: CancellationToken,
        deadline: Instant,
    ) -> Self {
        Self {
            session_id,
            workspace,
            blobs,
            progress,
            cancellation,
            deadline,
        }
    }

    /// Returns the session this call belongs to.
    pub const fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Returns the confined workspace.
    pub const fn workspace(&self) -> &'a dyn WorkspaceHandle {
        self.workspace
    }

    /// Returns the blob port.
    pub const fn blobs(&self) -> &'a dyn BlobSink {
        self.blobs
    }

    /// Returns the live output port.
    pub const fn progress(&self) -> &'a dyn ToolProgress {
        self.progress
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
            .field("cancellation", &self.cancellation)
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn WorkspaceHandle>();
    assert_send_sync::<dyn BlobSink>();
    assert_send_sync::<dyn ToolProgress>();
    assert_send_sync::<ToolContext<'static>>();
};
