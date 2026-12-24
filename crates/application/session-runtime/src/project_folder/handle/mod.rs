//! The tools' confined folder handle and blob sink.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    fmt,
    fs::Metadata,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use agent::re_exports::BoxFuture;
use folder::{
    EntryInfo, FileLimits, FileRead, FileStamp, Links, Listing, LocalWorkspaceHandle,
    OperationControl, ReadWindow, Tree, TreeLimits, WalkLimits, WorkspaceHandle, WorkspacePath,
};
use session::re_exports::MediaType;

use crate::SessionBlobs;

/// Opens the folder on first use.
///
/// Tools call it on the blocking pool, so the blocking open happens there too.
pub(crate) struct LazyHandle {
    root: PathBuf,
    limits: FileLimits,
    hidden: PathBuf,
    inner: OnceLock<LocalWorkspaceHandle>,
}

impl LazyHandle {
    pub(crate) fn new(root: PathBuf, limits: FileLimits, hidden: PathBuf) -> Self {
        Self {
            root,
            limits,
            hidden,
            inner: OnceLock::new(),
        }
    }

    fn handle(&self) -> Result<&LocalWorkspaceHandle, folder::Error> {
        if let Some(handle) = self.inner.get() {
            return Ok(handle);
        }
        let opened = LocalWorkspaceHandle::open(&self.root, self.limits)?.hiding(&self.hidden);
        // A racing opener won; its handle is the same directory.
        Ok(self.inner.get_or_init(|| opened))
    }
}

impl fmt::Debug for LazyHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LazyHandle")
            .field("root", &self.root)
            .field("open", &self.inner.get().is_some())
            .finish()
    }
}

impl WorkspaceHandle for LazyHandle {
    fn root(&self) -> &Path {
        &self.root
    }

    fn limits(&self) -> FileLimits {
        self.limits
    }

    fn check_directory(&self, path: &WorkspacePath) -> Result<(), folder::Error> {
        self.handle()?.check_directory(path)
    }

    fn read(&self, path: &WorkspacePath, window: ReadWindow) -> Result<FileRead, folder::Error> {
        self.handle()?.read(path, window)
    }

    fn write(&self, path: &WorkspacePath, contents: &[u8]) -> Result<FileStamp, folder::Error> {
        self.handle()?.write(path, contents)
    }

    fn stat(&self, path: &WorkspacePath) -> Result<Option<EntryInfo>, folder::Error> {
        self.handle()?.stat(path)
    }

    fn read_whole(&self, path: &WorkspacePath, limit: u64) -> Result<FileRead, folder::Error> {
        self.handle()?.read_whole(path, limit)
    }

    fn metadata(&self, path: &WorkspacePath, links: Links) -> Result<Metadata, folder::Error> {
        self.handle()?.metadata(path, links)
    }

    fn real_path(&self, path: &WorkspacePath) -> Result<WorkspacePath, folder::Error> {
        self.handle()?.real_path(path)
    }

    fn tree(
        &self,
        path: &WorkspacePath,
        limits: TreeLimits,
        control: &OperationControl,
    ) -> Result<Tree, folder::Error> {
        self.handle()?.tree(path, limits, control)
    }

    fn walk(&self, path: &WorkspacePath, limits: WalkLimits) -> Result<Listing, folder::Error> {
        self.handle()?.walk(path, limits)
    }
}

/// Tool output blobs through the session's blob port.
pub(crate) struct SessionBlobSink(pub(crate) Arc<dyn SessionBlobs>);

impl fmt::Debug for SessionBlobSink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionBlobSink")
    }
}

impl agent::BlobSink for SessionBlobSink {
    fn put<'a>(
        &'a self,
        media_type: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<agent::BlobRef, agent::Error>> {
        Box::pin(async move {
            let media = MediaType::new(media_type).map_err(|source| {
                error_base::translate::<_, agent::Error>(
                    source,
                    agent::ErrorKind::Blobs,
                    "blob media type is invalid",
                )
            })?;
            let blob = self.0.put(media, bytes).await.map_err(|source| {
                error_base::translate::<_, agent::Error>(
                    source,
                    agent::ErrorKind::Blobs,
                    "blob write failed",
                )
            })?;
            agent::BlobRef::try_new(blob.digest, blob.size, blob.media_type.as_str())
        })
    }
}
