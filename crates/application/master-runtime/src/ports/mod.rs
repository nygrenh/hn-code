//! The ports the binary composes into a runtime.
use crate::prelude::*;

use std::{fmt, path::Path, sync::Arc};

use agent::{ModelProvider, ToolRegistry};
use base::{BoxError, BoxFuture};
use blobs::{BlobEntry, BlobStore, GcReport, GcRequest};
use catalog::{MasterStore, ModelProfile};
use exec::CommandExecutor;
use key_store::{KeyStore, ProviderSecret};
use runtime_base::BlockingPool;
use session::SessionStore;
use session_runtime::{SessionBlobs, SessionSpools, StoreBlobs};
use worktree::Workspace;

/// Builds a provider from profile metadata and its secret (S3-1 §2.11).
///
/// An open, object-safe port; the binary registers its provider adapters behind it.
/// The runtime caches built providers per profile revision.
pub trait ModelProviderFactory: Send + Sync {
    /// Builds the provider of `profile`, whose secret is `secret` when one is configured.
    ///
    /// `Ok(None)` means the profile is unusable, for example an unknown provider kind;
    /// turns on it then fail `no_profile`. The secret is borrowed and zeroized by its
    /// owner afterwards; implementations must not log it.
    ///
    /// # Errors
    ///
    /// An operational failure, reported as [`ErrorKind::Provider`]; the session actor then
    /// stops and the supervisor restarts it with backoff. Nothing is cached on error.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn build(
        &self,
        profile: &ModelProfile,
        secret: Option<&ProviderSecret>,
    ) -> Result<Option<Arc<dyn ModelProvider>>, Error>;
}

/// Opens the blob store of one session directory.
///
/// An open, object-safe port. [`StoreBlobsFactory`] adapts any `BlobStore` constructor.
/// The janitor's garbage collection (S3-3 §7.4) lists and collects through it too.
pub trait SessionBlobsFactory: Send + Sync {
    /// Returns the session blob port for the absolute `session_dir`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the store cannot be built; the actor is not opened.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn open(&self, session_dir: &Path) -> Result<Arc<dyn SessionBlobs>, Error>;

    /// Lists the blobs stored in `session_dir`, in no particular order.
    ///
    /// Must not create the directory. The caller owns the deadline; dropping the
    /// future only stops the wait.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the store cannot be built or listed. No side effects.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn list<'a>(&'a self, session_dir: &'a Path) -> BoxFuture<'a, Result<Vec<BlobEntry>, Error>>;

    /// Runs [`BlobStore::collect_garbage`] on the store of `session_dir`.
    ///
    /// Must not create the directory. The caller owns the deadline; dropping the
    /// future only stops the wait.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the store cannot be built or a removal failed; blobs
    /// removed before the failure stay removed.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn collect_garbage<'a>(
        &'a self,
        session_dir: &'a Path,
        request: GcRequest,
    ) -> BoxFuture<'a, Result<GcReport, Error>>;
}

/// Opens the output spool directory of one session (S3-3 §6.3).
///
/// An open, object-safe port; the binary adapts its blob store's spools to it.
pub trait SessionSpoolsFactory: Send + Sync {
    /// Returns the spool port for the absolute `session_dir`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the spools cannot be opened; the actor is not opened.
    ///
    /// # Panics
    ///
    /// Never panics.
    fn open(&self, session_dir: &Path) -> Result<Arc<dyn SessionSpools>, Error>;
}

/// A [`SessionBlobsFactory`] over a `BlobStore` constructor, staging text in
/// `<session>/blobs/tmp` through [`StoreBlobs`].
pub struct StoreBlobsFactory<F> {
    open: F,
    pool: BlockingPool,
    max_bytes: u64,
}

impl<F> StoreBlobsFactory<F> {
    /// Uses `open` to build each session's store; `max_bytes` caps one blob.
    pub const fn new(open: F, pool: BlockingPool, max_bytes: u64) -> Self {
        Self {
            open,
            pool,
            max_bytes,
        }
    }
}

impl<F> fmt::Debug for StoreBlobsFactory<F> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoreBlobsFactory")
            .field("max_bytes", &self.max_bytes)
            .finish_non_exhaustive()
    }
}

impl<F, B, E> StoreBlobsFactory<F>
where
    F: Fn(&Path) -> Result<B, E> + Send + Sync,
    E: Into<BoxError>,
{
    fn store(&self, session_dir: &Path) -> Result<B, Error> {
        (self.open)(session_dir)
            .map_err(|source| master_runtime_err!(Io, "blob store not opened", source.into()))
    }
}

impl<F, B, E> SessionBlobsFactory for StoreBlobsFactory<F>
where
    F: Fn(&Path) -> Result<B, E> + Send + Sync,
    B: BlobStore + 'static,
    E: Into<BoxError>,
{
    fn list<'a>(&'a self, session_dir: &'a Path) -> BoxFuture<'a, Result<Vec<BlobEntry>, Error>> {
        Box::pin(async move {
            self.store(session_dir)?
                .list()
                .await
                .map_err(|source| master_runtime_err!(Io, "blobs not listed", source))
        })
    }

    fn collect_garbage<'a>(
        &'a self,
        session_dir: &'a Path,
        request: GcRequest,
    ) -> BoxFuture<'a, Result<GcReport, Error>> {
        Box::pin(async move {
            self.store(session_dir)?
                .collect_garbage(request)
                .await
                .map_err(|source| master_runtime_err!(Io, "blob garbage not collected", source))
        })
    }

    fn open(&self, session_dir: &Path) -> Result<Arc<dyn SessionBlobs>, Error> {
        let store = self.store(session_dir)?;
        Ok(Arc::new(StoreBlobs::new(
            store,
            session_dir.join("blobs").join("tmp"),
            self.pool.clone(),
            self.max_bytes,
        )))
    }
}

/// Everything the runtime runs against. The binary composes the adapters.
#[derive(Clone)]
pub struct MasterPorts {
    /// `master.db`, opened at [`DataDir::master_db_path`](crate::DataDir::master_db_path).
    pub master_store: Arc<dyn MasterStore>,
    /// Opens session databases.
    pub session_store: Arc<dyn SessionStore>,
    /// Opens each session's blob store.
    pub blobs: Arc<dyn SessionBlobsFactory>,
    /// The master identity and provider secrets. A file backend lives at
    /// [`DataDir::keys_dir`](crate::DataDir::keys_dir), where startup finds orphan secrets.
    pub keys: Arc<dyn KeyStore>,
    /// Builds providers from profiles.
    pub providers: Arc<dyn ModelProviderFactory>,
    /// The tools offered to models.
    pub tools: Arc<dyn ToolRegistry>,
    /// Git worktrees of every project's sessions.
    pub workspace: Arc<dyn Workspace>,
    /// Runs processes; its slots are the master's only process bound (E-P4-1).
    pub executor: Arc<dyn CommandExecutor>,
    /// Opens each session's output spools.
    pub spools: Arc<dyn SessionSpoolsFactory>,
    /// Runs key-store, filesystem and reconcile work off the executor.
    pub pool: BlockingPool,
}

impl fmt::Debug for MasterPorts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MasterPorts")
            .field("keys", &self.keys)
            .field("tools", &self.tools.descriptors().len())
            .finish_non_exhaustive()
    }
}
