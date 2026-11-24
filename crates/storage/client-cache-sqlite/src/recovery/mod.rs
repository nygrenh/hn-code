//! Open with schema-mismatch recovery: keep the registry, drop the outbox and the cache.
use crate::prelude::*;

use std::path::{Path, PathBuf};

use client_state::RegistryRecord;
use sqlx::migrate::Migrator;
use storage_base::{OpenMode, Pragmas, SqliteDb, open_sqlite};
use tokio::time::Instant;

use crate::error::from_open;
use crate::lock::{DbLock, LOCK_WAIT, wait};
use crate::registry;
use crate::store::{OpenOutcome, RebuiltRegistry};

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

const SQLITE_CORRUPT: i32 = 11;
const SQLITE_NOTADB: i32 = 26;

/// An open database with the shared lock its handle holds.
pub(crate) struct Opened {
    pub(crate) db: SqliteDb,
    pub(crate) outcome: OpenOutcome,
    pub(crate) lock: DbLock,
}

/// Opens `path`, rebuilding it once on a schema mismatch or a damaged file.
///
/// Every handle holds the sidecar lock shared; a rebuild holds it exclusively,
/// so it never replaces a file another handle has open.
pub(crate) async fn open(path: &Path) -> Result<Opened, Error> {
    let lock = DbLock::open(&sibling(path, ".lock"))?;
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        lock.shared(deadline).await?;
        match open_current(path, OpenMode::Create).await {
            Ok(db) => return Ok(opened(db, OpenOutcome::Opened, lock)),
            Err(error) if needs_rebuild(&error) => lock.unlock()?,
            Err(error) => return Err(from_open(error)),
        }
        if lock.try_exclusive()? {
            let result = open_exclusive(path).await;
            // Downgrade; the gap is only seen by a process of another schema.
            lock.unlock()?;
            let (db, outcome) = result?;
            lock.shared(deadline).await?;
            return Ok(opened(db, outcome, lock));
        }
        // Another process holds the file open or is rebuilding it.
        wait(deadline).await?;
    }
}

fn opened(db: SqliteDb, outcome: OpenOutcome, lock: DbLock) -> Opened {
    Opened { db, outcome, lock }
}

/// Under the exclusive lock: a concurrent rebuild may already have fixed the file.
async fn open_exclusive(path: &Path) -> Result<(SqliteDb, OpenOutcome), Error> {
    match open_current(path, OpenMode::Create).await {
        Ok(db) => Ok((db, OpenOutcome::Opened)),
        Err(error) if needs_rebuild(&error) => {
            let registry = rebuild(path).await?;
            let db = open_current(path, OpenMode::Existing)
                .await
                .map_err(from_open)?;
            Ok((db, OpenOutcome::Rebuilt { registry }))
        }
        Err(error) => Err(from_open(error)),
    }
}

async fn open_current(path: &Path, mode: OpenMode) -> Result<SqliteDb, storage_base::Error> {
    open_sqlite(path, mode, &Pragmas::client(), &MIGRATOR).await
}

/// A schema this build does not know, or a file SQLite cannot read.
fn needs_rebuild(error: &storage_base::Error) -> bool {
    match error.kind() {
        storage_base::ErrorKind::SchemaMismatch => true,
        storage_base::ErrorKind::Database => is_damaged(error),
        _ => false,
    }
}

fn is_damaged(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(error) = current {
        if let Some(sqlx::Error::Database(database)) = error.downcast_ref::<sqlx::Error>() {
            return database
                .code()
                .and_then(|code| code.parse::<i32>().ok())
                .is_some_and(|code| matches!(code & 0xff, SQLITE_CORRUPT | SQLITE_NOTADB));
        }
        current = error.source();
    }
    false
}

/// Writes the salvaged registry to a fresh sibling file and swaps it in.
async fn rebuild(path: &Path) -> Result<RebuiltRegistry, Error> {
    let (masters, registry) = match read_masters(path).await? {
        Some(masters) => (masters, RebuiltRegistry::Kept),
        None => (Vec::new(), RebuiltRegistry::Dropped),
    };
    let fresh = sibling(path, ".rebuild");
    remove_database(&fresh)?;
    let db = open_current(&fresh, OpenMode::Create)
        .await
        .map_err(from_open)?;
    let written = write_masters(&db, &masters).await;
    db.close().await;
    written?;
    for suffix in ["-wal", "-shm"] {
        if sibling(&fresh, suffix).exists() {
            return Err(client_cache_err!(Io, "rebuilt database kept its wal"));
        }
    }
    // The old file's WAL was checkpointed at close; without this a stale one
    // would be replayed into the rebuilt file.
    remove_file(&sibling(path, "-wal"))?;
    remove_file(&sibling(path, "-shm"))?;
    std::fs::rename(&fresh, path)
        .map_err(|error| client_cache_err!(Io, "cannot replace the client database", error))?;
    Ok(registry)
}

/// Reads the registry through a lenient migrator; a damaged file or an unreadable
/// registry yields `None` and a warning. Lock waits and i/o failures are returned.
async fn read_masters(path: &Path) -> Result<Option<Vec<RegistryRecord>>, Error> {
    // Accepted exception: sqlx 0.8 has no public constructor for a migrator that
    // tolerates unknown applied versions, so this sets the `#[doc(hidden)]`
    // `ignore_missing` field. The workspace pins `sqlx = "0.8.6"`; recheck on upgrade.
    let lenient = Migrator {
        ignore_missing: true,
        ..Migrator::DEFAULT
    };
    let db = match open_sqlite(path, OpenMode::Existing, &Pragmas::client(), &lenient).await {
        Ok(db) => db,
        Err(error) if error.kind() == storage_base::ErrorKind::SchemaMismatch => {
            return Err(error_base::translate::<storage_base::Error, Error>(
                error,
                ErrorKind::SchemaMismatch,
                "client database does not match and cannot be salvaged",
            ));
        }
        Err(error) if is_damaged(&error) => {
            warn!(error = %error, "client database is damaged; paired masters are dropped");
            return Ok(None);
        }
        Err(error) => return Err(from_open(error)),
    };
    let read = async {
        let mut conn = db.pool().acquire().await.sql()?;
        registry::all(&mut conn).await
    }
    .await;
    db.close().await;
    match read {
        Ok(masters) => Ok(Some(masters)),
        Err(error) if matches!(error.kind(), ErrorKind::Busy | ErrorKind::Io) => Err(error),
        Err(error) => {
            warn!(error = %error, "master registry is unreadable; paired masters are dropped");
            Ok(None)
        }
    }
}

async fn write_masters(db: &SqliteDb, masters: &[RegistryRecord]) -> Result<(), Error> {
    let mut tx = db.pool().begin_with("BEGIN IMMEDIATE").await.sql()?;
    for record in masters {
        registry::upsert(&mut tx, record).await?;
    }
    tx.commit().await.sql()
}

/// `path` with `suffix` appended to its file name.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn remove_database(path: &Path) -> Result<(), Error> {
    for suffix in ["", "-wal", "-shm"] {
        remove_file(&sibling(path, suffix))?;
    }
    Ok(())
}

fn remove_file(path: &Path) -> Result<(), Error> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(client_cache_err!(
            Io,
            "cannot remove a stale database file",
            error
        )),
    }
}
