//! Composition: the data directory, the adapters and the master runtime.
use crate::prelude::*;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use blobs_fs::{FileBlobStore, FileUploadStage, FsLimits};
use catalog::MasterStore;
use env_nix::{NixEnvironments, NixEnvironmentsConfig};
use exec_local::{LocalExecutor, LocalExecutorConfig};
use folder_git::GitChangeTracker;
use key_store::FileKeyStore;
use master_endpoint::UploadFault;
use master_runtime::{DataDir, MasterPorts, MasterRuntime, OperationIndex, StoreBlobsFactory};
use master_sqlite::{SqliteMasterStore, re_exports::OpenMode};
use observe_base::tracing::warn;
use process_tree_base::TreeReaper;
use runtime_base::{BlockingPool, BlockingPoolLimits};
use session_sqlite::SqliteSessionStore;

use crate::{
    config::Settings,
    providers::{self, Providers},
    spools::FsSpoolsFactory,
};

pub(crate) use reaper::Reaper;

mod reaper;
mod script;

/// Opening the data directory, the key store and `master.db`, each.
const OPEN_DEADLINE: Duration = Duration::from_secs(30);
/// Runtime startup, including the catalog reconcile.
const START_DEADLINE: Duration = Duration::from_secs(120);
/// Margin over the runtime's own shutdown deadlines.
const STOP_MARGIN: Duration = Duration::from_secs(10);

/// The blocking pool every adapter shares. [`Self::close`] drains it.
#[derive(Clone)]
pub(crate) struct Pool(BlockingPool);

impl Pool {
    pub(crate) fn new() -> Self {
        Self(BlockingPool::new(BlockingPoolLimits::DEFAULT))
    }

    /// Runs blocking filesystem work, bounded by [`OPEN_DEADLINE`].
    pub(crate) async fn run<T, F>(&self, task: &'static str, work: F) -> Result<T, Error>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        tokio::time::timeout(OPEN_DEADLINE, self.0.run(task, work))
            .await
            .map_err(|_elapsed| master_err!(Timeout, "filesystem did not answer in time"))?
            .map_err(|error| master_err!(Runtime, "blocking work did not run", error))
    }

    /// Closes the pool and waits for running jobs until a short deadline.
    pub(crate) async fn close(&self) {
        if let Err(error) = self.0.shutdown(Instant::now() + OPEN_DEADLINE).await {
            warn!(error = %error, "blocking pool did not drain");
        }
    }
}

/// Validates, creates and locks the data directory off the executor.
///
/// # Errors
///
/// `DataDirLocked` when another master holds it, `DataDir` for permissions or I/O,
/// `Timeout` when the filesystem does not answer in time.
pub(crate) async fn open_data_dir(pool: &Pool, path: &Path) -> Result<DataDir, Error> {
    let path = path.to_path_buf();
    pool.run("open-data-dir", move || DataDir::open(path))
        .await?
        .map_err(|error| Error::runtime(error, "data directory not opened"))
}

/// Opens the adapters at the paths `dir` names and starts the runtime; the first
/// start creates the master identity in the key store. `reaper` ends the processes of
/// dropped commands, scripts and captures, so its worker must outlive the runtime.
///
/// # Errors
///
/// `DataDir` for the key store or the kept environments, `Store` for `master.db`, then runtime start errors;
/// `Timeout` past a deadline. Nothing keeps running on error.
pub(crate) async fn start(
    pool: &Pool,
    dir: DataDir,
    settings: &Settings,
    reaper: TreeReaper,
) -> Result<MasterRuntime, Error> {
    let keys_dir = dir.keys_dir();
    let keys = pool
        .run("open-key-store", move || FileKeyStore::open(keys_dir))
        .await?
        .map_err(|error| master_err!(DataDir, "key store not opened", error))?;
    let master_store = tokio::time::timeout(
        OPEN_DEADLINE,
        SqliteMasterStore::open(&dir.master_db_path(), OpenMode::Create),
    )
    .await
    .map_err(|_elapsed| master_err!(Timeout, "master database did not open in time"))?
    .map_err(Error::store_open)?;
    let config = settings.runtime().clone();
    let operations = OperationIndex::default();
    let tools = script::tools(dir.root(), reaper.clone(), operations.clone())?;
    let nix = pool.run("locate-nix", env_nix::locate_nix).await?;
    let environments = environments(dir.root(), nix, reaper.clone()).await?;
    // The executor's slots are the only process bound (E-P4-1).
    let executor = LocalExecutor::new(
        LocalExecutorConfig::default().with_max_processes(config.parts().process_slots),
    )
    .map_err(|error| master_err!(Config, "process executor is invalid", error))?
    .with_reaper(reaper);
    let ports = MasterPorts {
        master_store: Arc::new(master_store) as Arc<dyn MasterStore>,
        session_store: Arc::new(SqliteSessionStore::new()),
        blobs: Arc::new(StoreBlobsFactory::new(
            blob_store(pool),
            pool.0.clone(),
            config.parts().blob_max_bytes,
        )),
        keys: Arc::new(keys),
        providers: Arc::new(Providers),
        catalogs: providers::catalogs()?,
        tools: Arc::new(tools),
        tracker: Arc::new(GitChangeTracker::default()),
        executor: Arc::new(executor),
        environments: Arc::new(environments),
        operations,
        spools: Arc::new(FsSpoolsFactory::new(blob_store(pool))),
        pool: pool.0.clone(),
    };
    tokio::time::timeout(START_DEADLINE, MasterRuntime::start(dir, ports, config))
        .await
        .map_err(|_elapsed| master_err!(Timeout, "master runtime did not start in time"))?
        .map_err(|error| Error::runtime(error, "master runtime not started"))
}

/// Opens the kept project environments. Without Nix the master runs, and only a capture
/// is refused.
pub(crate) async fn environments(
    root: &Path,
    nix: Option<PathBuf>,
    reaper: TreeReaper,
) -> Result<NixEnvironments, Error> {
    let opening = NixEnvironments::open(NixEnvironmentsConfig {
        nix,
        git: "git".into(),
        directory: root.join("environments"),
        reaper,
    });
    tokio::time::timeout(OPEN_DEADLINE, opening)
        .await
        .map_err(|_elapsed| master_err!(Timeout, "project environments did not open in time"))?
        .map_err(|error| master_err!(DataDir, "project environments not opened", error))
}

/// The blob store of one session directory, for the endpoint's `ReadBlob`.
pub(crate) fn blob_store(
    pool: &Pool,
) -> impl Fn(&Path) -> Result<FileBlobStore, blobs_fs::Error> + Send + Sync + 'static {
    let pool = pool.0.clone();
    move |session_dir: &Path| {
        FileBlobStore::new(session_dir.to_path_buf(), pool.clone(), FsLimits::DEFAULT)
    }
}

/// Opens each session's upload stage over the same files as [`blob_store`].
pub(crate) fn upload_stage(
    pool: &Pool,
) -> impl Fn(&Path) -> Result<FileUploadStage, blobs_fs::Error> + Send + Sync + 'static {
    let open = blob_store(pool);
    move |session_dir: &Path| open(session_dir).map(|store| store.upload_stage())
}

/// Names the endpoint's [`UploadFault`] of a staging error; `None` is operational.
pub(crate) fn upload_fault(error: &blobs_fs::Error) -> Option<UploadFault> {
    use blobs_fs::ErrorKind as Kind;
    Some(match error.kind() {
        Kind::NotFound => UploadFault::NotFound,
        Kind::OffsetMismatch { received } => UploadFault::Offset { received },
        Kind::Incomplete => UploadFault::Incomplete,
        Kind::DigestMismatch | Kind::SizeMismatch => UploadFault::DigestMismatch,
        Kind::TooLarge => UploadFault::TooLarge,
        Kind::QuotaExceeded => UploadFault::QuotaExceeded,
        Kind::Busy => UploadFault::Busy,
        Kind::Conflict => UploadFault::Conflict,
        Kind::InvalidRequest => UploadFault::Invalid,
        Kind::InvalidRoot | Kind::Corrupt | Kind::Io | Kind::Internal => return None,
    })
}

/// Stops the runtime: actors drain, then the catalog, and the data-directory lock is
/// released.
///
/// # Errors
///
/// `Runtime` when a task had to be aborted, `Timeout` past the runtime's own deadlines
/// plus a margin; no runtime task outlives the call either way.
pub(crate) async fn stop(runtime: MasterRuntime, settings: &Settings) -> Result<(), Error> {
    let parts = settings.runtime().parts();
    let bound = parts.actor_shutdown_deadline + parts.store_op_deadline * 2 + STOP_MARGIN;
    tokio::time::timeout(bound, runtime.shutdown())
        .await
        .map_err(|_elapsed| master_err!(Timeout, "master runtime did not stop in time"))?
        .map_err(|error| Error::runtime(error, "master runtime did not stop cleanly"))
}
