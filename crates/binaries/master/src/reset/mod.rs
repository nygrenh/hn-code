//! Offline master database reset; never opens a database or key store.
use crate::prelude::*;

use std::{fs, io, path::PathBuf};

use master_runtime::DataDir;

use crate::compose::Pool;

/// Deletes only the master database and SQLite sidecars, holding the lifetime lock.
///
/// Each blocking operation has the pool's open deadline; cleanup drains the pool.
/// Cancellation after work starts does not interrupt filesystem calls or release the
/// lock early. No server, key store or database is opened. All targets are checked
/// before deleting any; an I/O failure during deletion may leave a partial reset.
/// Missing files are successful, so a partial reset can be retried.
///
/// # Errors
///
/// `DataDirLocked` if a master owns the directory, `DataDir` for directory failures,
/// `Store` for unsafe database entries or deletion failures, `Timeout` past the pool
/// deadline, or `Runtime` for blocking-pool failure. Deleted files are not restored.
///
/// # Panics
///
/// Never panics.
pub(crate) async fn run(path: PathBuf) -> Result<(), Error> {
    let pool = Pool::new();
    let result = pool.run("reset-master-db", move || reset(path)).await;
    pool.close().await;
    result??;
    crate::args::write_output(
        "master database reset: registered devices, projects, profiles and session index removed; \
         identity keys, master.toml and session files retained; retained sessions are no longer \
         indexed and may be quarantined at next start\n",
    )
}

fn reset(path: PathBuf) -> Result<(), Error> {
    let dir = DataDir::open(path)
        .map_err(|error| Error::runtime(error, "data directory not opened for reset"))?;
    let targets = ["master.db", "master.db-wal", "master.db-shm"].map(|name| dir.root().join(name));
    for path in &targets {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_file() => {}
            Ok(_) => {
                return Err(master_err!(
                    Store,
                    "database reset requires regular files, without symlinks; no database files removed"
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(master_err!(
                    Store,
                    "database reset targets cannot be inspected; no database files removed",
                    error
                ));
            }
        }
    }
    for path in targets {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(master_err!(
                    Store,
                    "database reset incomplete; some database files may already be removed; rerun to finish",
                    error
                ));
            }
        }
    }
    Ok(())
}
