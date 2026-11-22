//! `client.db` in the config directory: the master registry, the durable
//! outbox and the offline cache, shared with the GUI. Every call blocks.
use crate::prelude::*;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use client_cache_sqlite::SqliteClientCache;
use client_runtime::RuntimeStores;
use client_runtime::re_exports::{ClientRegistry, MasterId, RegistryRecord};

use crate::config::Settings;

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
    pub(crate) fn runtime_stores(&self) -> RuntimeStores {
        RuntimeStores {
            registry: Some(Arc::new(self.cache.clone())),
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

/// Creates `dir` and missing parents, private to the user on Unix.
pub(crate) fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}
