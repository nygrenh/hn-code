//! `client.db` in the config directory: the master registry, the durable
//! outbox and the offline cache, shared with the GUI. Every call blocks.
use crate::prelude::*;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use client_cache_sqlite::SqliteClientCache;
use client_runtime::RuntimeStores;
use client_runtime::re_exports::{ClientRegistry, MasterId, RegistryRecord, Timestamp};

use crate::config::Settings;

/// Deletes the client database under its exclusive lifecycle lock, without opening it.
/// Keys and other config files are preserved. Blocks until the filesystem calls return.
///
/// # Errors
///
/// [`ErrorKind::LocalStore`] if another client holds the database open or deletion
/// fails. A deletion failure can leave a partially removed database; retry the reset.
pub(crate) fn reset(settings: &Settings) -> Result<ResetReport, Error> {
    let path = settings.client_db_path();
    let existed = path.exists();
    SqliteClientCache::reset(&path).map_err(|error| {
        cli_err!(
            LocalStore,
            format!("client database {} cannot be reset", path.display()),
            error
        )
    })?;
    Ok(ResetReport {
        existed,
        database: path,
        keys: settings.keys_path(),
    })
}

/// What [`reset`] did.
#[derive(Debug)]
pub(crate) struct ResetReport {
    /// Whether a database was there to remove.
    pub(crate) existed: bool,
    /// The database path.
    pub(crate) database: PathBuf,
    /// The key store, which a reset keeps.
    pub(crate) keys: PathBuf,
}

impl ResetReport {
    /// The human line.
    pub(crate) fn text(&self) -> String {
        if self.existed {
            format!(
                "client database reset: masters, queued changes and cache removed ({}); device keys kept ({})",
                self.database.display(),
                self.keys.display()
            )
        } else {
            format!(
                "no client database at {}; nothing to reset",
                self.database.display()
            )
        }
    }

    /// The JSON object.
    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "reset": self.existed,
            "database": self.database.display().to_string(),
            "keys_kept": self.keys.display().to_string(),
        })
    }
}

/// The opened `client.db`. Clones share one connection.
#[derive(Clone, Debug)]
pub(crate) struct Store {
    cache: SqliteClientCache,
}

impl Store {
    /// Creates the config directory and opens or creates `client.db`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LocalStore`] when the directory cannot be created or the
    /// file cannot be opened; the message names the path.
    pub(crate) fn open(settings: &Settings) -> Result<Self, Error> {
        let dir = settings.dir();
        create_private_dir(dir).map_err(|error| {
            cli_err!(
                LocalStore,
                format!("config directory {} cannot be created", dir.display()),
                error
            )
        })?;
        let path = settings.client_db_path();
        let cache = SqliteClientCache::open(&path).map_err(|error| {
            cli_err!(
                LocalStore,
                format!("client database {} cannot be opened", path.display()),
                error
            )
        })?;
        Ok(Self { cache })
    }

    /// Every registered master.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LocalStore`] when the registry cannot be read.
    pub(crate) fn masters(&self) -> Result<Vec<RegistryRecord>, Error> {
        self.cache
            .masters()
            .map_err(|error| cli_err!(LocalStore, "master registry cannot be read", error))
    }

    /// Turns `master`'s connect-on-start on or off; the rest of its entry stays.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Usage`] for an unknown master, [`ErrorKind::LocalStore`]
    /// when the registry cannot be written; nothing changes then.
    pub(crate) fn set_auto_connect(
        &self,
        master: MasterId,
        auto_connect: bool,
    ) -> Result<RegistryRecord, Error> {
        let mut record = self
            .masters()?
            .into_iter()
            .find(|record| record.master_id() == master)
            .ok_or_else(|| cli_err!(Usage, "the master is not registered"))?;
        record.auto_connect = auto_connect;
        self.cache
            .upsert_master(&record)
            .map_err(|error| cli_err!(LocalStore, "master registry cannot be written", error))?;
        Ok(record)
    }

    /// One `client.db` behind the runtime's registry, outbox and cache.
    pub(crate) fn runtime_stores(&self, start: StartConnect) -> RuntimeStores {
        let registry: Arc<dyn ClientRegistry> = match start {
            StartConnect::Registered => Arc::new(self.cache.clone()),
            StartConnect::Only(only) => Arc::new(Focused {
                cache: self.cache.clone(),
                only,
            }),
        };
        RuntimeStores {
            registry: Some(registry),
            outbox: Some(Arc::new(self.cache.clone())),
            cache: Some(Box::new(self.cache.clone())),
        }
    }

    /// Finishes queued writes and closes the file; later calls fail.
    pub(crate) fn close(&self) {
        if let Err(error) = self.cache.close() {
            observe_base::tracing::warn!(%error, "client database did not close cleanly");
        }
    }
}

/// Which registered masters the runtime connects on start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StartConnect {
    /// Each one whose `auto_connect` is on.
    Registered,
    /// At most this one, as `--master` asks; `None` when it matched nothing.
    Only(Option<MasterId>),
}

/// The registry as the runtime reads it under [`StartConnect::Only`]: other
/// masters load with `auto_connect` off. Only reads are masked, so the stored
/// setting never changes.
#[derive(Debug)]
struct Focused {
    cache: SqliteClientCache,
    only: Option<MasterId>,
}

impl ClientRegistry for Focused {
    fn masters(&self) -> Result<Vec<RegistryRecord>, client_state::Error> {
        let mut records = self.cache.masters()?;
        for record in &mut records {
            record.auto_connect &= Some(record.master_id()) == self.only;
        }
        Ok(records)
    }

    fn upsert_master(&self, record: &RegistryRecord) -> Result<(), client_state::Error> {
        self.cache.upsert_master(record)
    }

    fn record_ready(&self, master: MasterId, at: Timestamp) -> Result<(), client_state::Error> {
        self.cache.record_ready(master, at)
    }

    fn revoke_master(&self, master: MasterId) -> Result<(), client_state::Error> {
        self.cache.revoke_master(master)
    }

    fn remove_master(&self, master: MasterId) -> Result<(), client_state::Error> {
        self.cache.remove_master(master)
    }
}

/// Creates `dir` and missing parents, private to the user on Unix.
pub(crate) fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}
