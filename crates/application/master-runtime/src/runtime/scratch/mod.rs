//! Read-only views of a session's scratch folder for clients.
use crate::prelude::*;

use std::{io, path::PathBuf, sync::Arc, time::Instant};

use folder::{
    ErrorKind as FolderError, FileRead, OperationControl, ReadWindow, ScratchFolder,
    ScratchListing, ScratchPath,
};
use id_base::SessionId;
use integrity_base::BlobDigest;
use runtime_base::CancellationToken;
use tokio::sync::Semaphore;

use super::MasterRuntime;
use crate::data_dir::scratch_dir;

pub use problem::ScratchProblem;

mod problem;

/// Most scratch reads at once; the rest waits, so they never fill the blocking pool.
const MAX_READS: usize = 4;
/// What a name that is not UTF-8 shows in place of its unusable bytes.
const STAND_IN: char = '\u{FFFD}';

/// Which part of a scratch file to read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScratchRange {
    /// The file, relative to the scratch folder.
    pub path: String,
    /// Where the part starts.
    pub offset: u64,
    /// Most bytes to return.
    pub len: u32,
    /// The version that the earlier parts came from.
    pub stamp: Option<BlobDigest>,
}

/// Part of a scratch file.
#[derive(Clone, Eq, PartialEq)]
pub struct ScratchPart {
    /// Where `data` starts.
    pub offset: u64,
    /// The size of this version of the file.
    pub total_size: u64,
    /// Names this version of the file; opaque.
    pub stamp: BlobDigest,
    /// The bytes.
    pub data: Vec<u8>,
}

impl std::fmt::Debug for ScratchPart {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScratchPart")
            .field("offset", &self.offset)
            .field("total_size", &self.total_size)
            .field("data", &self.data.len())
            .finish_non_exhaustive()
    }
}

/// Bounds the reads of all sessions.
#[derive(Debug)]
pub(super) struct ScratchReads(Arc<Semaphore>);

impl Default for ScratchReads {
    fn default() -> Self {
        Self(Arc::new(Semaphore::new(MAX_READS)))
    }
}

impl ScratchReads {
    #[cfg(test)]
    pub(super) fn slots(&self) -> Arc<Semaphore> {
        Arc::clone(&self.0)
    }
}

/// Stops the blocking work when the caller stops waiting for it.
struct CancelOnDrop(CancellationToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl MasterRuntime {
    /// Absolute path of the session's scratch folder; `None` when it is not UTF-8. Reads
    /// nothing and creates nothing, so neither the session nor the folder need exist.
    pub fn scratch_root(&self, session_id: SessionId) -> Option<String> {
        self.scratch_path(session_id).to_str().map(str::to_owned)
    }

    fn scratch_path(&self, session_id: SessionId) -> PathBuf {
        scratch_dir(&self.shared.dir.session_dir(session_id))
    }

    /// Lists at most `limit` entries of one scratch folder, in the byte order of their names,
    /// after the name whose encoded bytes are `after`. An empty `path` is the scratch folder
    /// itself; a session without one lists as empty, and none is created.
    ///
    /// Works for archived sessions and while a turn runs; the actor is not involved.
    ///
    /// # Errors
    ///
    /// `Catalog` for an unknown session, `SessionUnavailable`, `Scratch` with the problem of
    /// the path, `Invalid{path}`, `Busy`, `ShuttingDown`, `Io`, and `Timeout` when the read
    /// did not finish within `store_op_deadline`, the wait for its turn included.
    ///
    /// # Cancellation
    ///
    /// Read-only. Dropping the future also stops the work it started at its next step.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_scratch(
        &self,
        session_id: SessionId,
        path: String,
        after: Option<Vec<u8>>,
        limit: usize,
    ) -> Result<ScratchListing, Error> {
        self.scratch(session_id, path, move |folder, path, control| {
            folder.list(path, after.as_deref(), limit, control)
        })
        .await
    }

    /// Reads part of a scratch file, as it was at one moment.
    ///
    /// # Errors
    ///
    /// As [`Self::list_scratch`]. `Scratch{Changed}` when the file is no longer the version
    /// of `range.stamp`; `Invalid{offset}` past the end of the file.
    ///
    /// # Cancellation
    ///
    /// As [`Self::list_scratch`].
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn read_scratch(
        &self,
        session_id: SessionId,
        range: ScratchRange,
    ) -> Result<ScratchPart, Error> {
        let ScratchRange {
            path,
            offset,
            len,
            stamp,
        } = range;
        let window = ReadWindow::new(offset, u64::from(len));
        let read: FileRead = self
            .scratch(session_id, path, move |folder, path, control| {
                folder.read_part(path, window, control)
            })
            .await?;
        let current = BlobDigest::of(&read.stamp().to_bytes());
        if stamp.is_some_and(|stamp| stamp != current) {
            return Err(refused(ScratchProblem::Changed, "file changed since"));
        }
        if read.offset() != offset {
            return Err(master_runtime_err!(
                Invalid { field: "offset" },
                "offset is past the end of the file"
            ));
        }
        Ok(ScratchPart {
            offset,
            total_size: read.file_size(),
            stamp: current,
            data: read.into_bytes(),
        })
    }

    async fn scratch<T, F>(&self, session_id: SessionId, path: String, work: F) -> Result<T, Error>
    where
        F: FnOnce(&ScratchFolder, &ScratchPath, &OperationControl) -> Result<T, folder::Error>
            + Send
            + 'static,
        T: Send + 'static,
    {
        self.available(session_id).await?;
        let scratch_path = ScratchPath::new(&path).map_err(|error| translate(error, &path))?;
        let deadline = Instant::now() + self.shared.deadline();
        let permit = tokio::time::timeout_at(
            deadline.into(),
            Arc::clone(&self.scratch_reads.0).acquire_owned(),
        )
        .await
        .map_err(|_elapsed| Error::timeout())?
        .map_err(|_closed| Error::shutting_down())?;
        let token = CancellationToken::new();
        let _cancel = CancelOnDrop(token.clone());
        let folder = ScratchFolder::new(self.scratch_path(session_id));
        let read = self
            .shared
            .ports
            .pool
            .run_by(deadline, "read scratch", move || {
                // Held by the work, which may outlive its caller for one step.
                let _permit = permit;
                work(
                    &folder,
                    &scratch_path,
                    &OperationControl::new(deadline, token),
                )
            });
        // One system call may hang on a dead mount, so the wait has the deadline too.
        let read = tokio::time::timeout_at(deadline.into(), read)
            .await
            .map_err(|_elapsed| Error::timeout())?
            .map_err(|source| match source.kind() {
                runtime_base::ErrorKind::QueueTimeout => Error::timeout(),
                _ => Error::runtime(source, "scratch folder not read"),
            })?;
        // A deleted session has no files: it must not look like an empty or a changed one.
        self.available(session_id).await?;
        read.map_err(|error| translate(error, &path))
    }
}

fn refused(problem: ScratchProblem, message: &'static str) -> Error {
    master_runtime_err!(Scratch { problem }, message)
}

/// Whether reading failed because the master lacks the permission, or the name cannot exist.
fn io_problem(error: &folder::Error) -> Option<ScratchProblem> {
    let source = std::error::Error::source(error)?.downcast_ref::<io::Error>()?;
    match source.kind() {
        io::ErrorKind::PermissionDenied => Some(ScratchProblem::Denied),
        io::ErrorKind::InvalidFilename => Some(ScratchProblem::Missing),
        _ => None,
    }
}

fn translate(error: folder::Error, path: &str) -> Error {
    let problem = match error.kind() {
        FolderError::NotFound if path.contains(STAND_IN) => ScratchProblem::NotUtf8,
        FolderError::NotFound => ScratchProblem::Missing,
        FolderError::NotDirectory => ScratchProblem::NotFolder,
        FolderError::IsDirectory => ScratchProblem::IsFolder,
        FolderError::PathEscape => ScratchProblem::Outside,
        FolderError::Changed => ScratchProblem::Changed,
        // A valid path was refused for what it leads to, any other for its form.
        FolderError::InvalidRequest { .. } if ScratchPath::new(path).is_ok() => {
            ScratchProblem::NotFile
        }
        FolderError::InvalidRequest { .. } => {
            return master_runtime_err!(Invalid { field: "path" }, "path is invalid", error);
        }
        FolderError::Timeout | FolderError::Cancelled => {
            return master_runtime_err!(Timeout, "scratch folder read timed out", error);
        }
        FolderError::Io => match io_problem(&error) {
            Some(problem) => problem,
            None => return master_runtime_err!(Io, "scratch folder not read", error),
        },
        _ => return master_runtime_err!(Internal, "scratch folder not read", error),
    };
    master_runtime_err!(Scratch { problem }, "scratch path cannot be read", error)
}
