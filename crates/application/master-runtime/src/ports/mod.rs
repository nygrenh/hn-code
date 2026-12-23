//! The ports the binary composes into a runtime.
use crate::prelude::*;

use std::{fmt, path::Path, sync::Arc};

use agent::{LocalModel, ModelProvider, ToolComposition};
use base::{BoxError, BoxFuture};
use blobs::BlobStore;
use catalog::{BaseUrl, MasterStore, ModelProfile};
use exec::{CommandExecutor, EnvironmentStore};
use folder::ChangeTracker;
use key_store::{KeyStore, ProviderSecret};
use runtime_base::{BlockingPool, CancellationToken};
use session::SessionStore;
use session_runtime::{SessionBlobs, SessionSpools, StoreBlobs};

use crate::ModelCatalogs;

pub use operations::OperationIndex;

mod operations;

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

    /// Fetches models from an unsaved local compatible endpoint. The default
    /// reports no discovery support.
    ///
    /// # Errors
    /// Provider errors describe authentication, I/O or malformed responses.
    /// An unsupported endpoint returns `Ok(None)` without I/O.
    ///
    /// # Deadlines and cancellation
    /// The caller sets the deadline. Implementations must cancel on token or
    /// future drop, perform no background work and keep no settings or key.
    ///
    /// # Panics
    /// Does not panic.
    fn probe_local_models<'a>(
        &'a self,
        _base_url: &'a BaseUrl,
        _api_key: Option<&'a str>,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<Option<Vec<LocalModel>>, agent::Error>> {
        Box::pin(async { Ok(None) })
    }
}

/// Opens the blob store of one session directory.
///
/// An open, object-safe port. [`StoreBlobsFactory`] adapts any `BlobStore` constructor.
/// Garbage collection (S3-3 §7.4) runs in the actor, through the port it returns.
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
    /// Model catalogue sources by provider kind.
    pub catalogs: ModelCatalogs,
    /// The tools offered to models.
    pub tools: Arc<ToolComposition>,
    /// Records which files each turn changed.
    pub tracker: Arc<dyn ChangeTracker>,
    /// Runs processes; its slots are the master's only process bound (E-P4-1).
    pub executor: Arc<dyn CommandExecutor>,
    /// Each session's physical operations; the script tool registers its helpers here.
    pub operations: OperationIndex,
    /// Captures and keeps project environments; [`exec::NoEnvironments`] has none.
    pub environments: Arc<dyn EnvironmentStore>,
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
            .field("catalogs", &self.catalogs)
            .field("environments", &self.environments)
            .field("tools", &self.tools.advertised().len())
            .finish_non_exhaustive()
    }
}
