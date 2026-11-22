//! Open with schema-mismatch recovery: keep the registry and outbox, drop the cache.
use crate::prelude::*;

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use client_state::RegistryRecord;
use sqlx::migrate::Migrator;
use storage_base::{OpenMode, Pragmas, SqliteDb, open_sqlite};

use crate::error::from_open;
use crate::outbox::{self, SalvagedIntent};
use crate::registry;
use crate::store::OpenOutcome;

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// Knows no migration and ignores applied ones, so a mismatched file still opens.
/// The fields are sqlx's semver-exempt constructor surface, pinned by the workspace.
static SALVAGE: Migrator = Migrator {
    migrations: Cow::Borrowed(&[]),
    ignore_missing: true,
    ..Migrator::DEFAULT
};

/// What survives a rebuild.
struct Salvage {
    masters: Vec<RegistryRecord>,
    intents: Vec<SalvagedIntent>,
}

/// Opens `path`, rebuilding it once on a schema mismatch.
pub(crate) async fn open(path: &Path) -> Result<(SqliteDb, OpenOutcome), Error> {
    match open_sqlite(path, OpenMode::Create, &Pragmas::client(), &MIGRATOR).await {
        Ok(db) => Ok((db, OpenOutcome::Opened)),
        Err(error) if error.kind() == storage_base::ErrorKind::SchemaMismatch => {
            rebuild(path).await?;
            let db = open_sqlite(path, OpenMode::Existing, &Pragmas::client(), &MIGRATOR)
                .await
                .map_err(from_open)?;
            Ok((db, OpenOutcome::Rebuilt))
        }
        Err(error) => Err(from_open(error)),
    }
}

async fn rebuild(path: &Path) -> Result<(), Error> {
    let salvage = read_salvage(path).await?;
    let fresh = sibling(path, ".rebuild");
    remove_database(&fresh)?;
    let db = open_sqlite(&fresh, OpenMode::Create, &Pragmas::client(), &MIGRATOR)
        .await
        .map_err(from_open)?;
    let written = write_salvage(&db, &salvage).await;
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
        .map_err(|error| client_cache_err!(Io, "cannot replace the client database", error))
}

/// Reads the registry and outbox through the lenient migrator.
async fn read_salvage(path: &Path) -> Result<Salvage, Error> {
    let db = open_sqlite(path, OpenMode::Existing, &Pragmas::client(), &SALVAGE)
        .await
        .map_err(|error| {
            error_base::translate::<storage_base::Error, Error>(
                error,
                ErrorKind::SchemaMismatch,
                "client database does not match and cannot be salvaged",
            )
        })?;
    let read = async {
        let mut conn = db.pool().acquire().await.sql()?;
        let masters = registry::all(&mut conn).await?;
        let intents = outbox::all(&mut conn).await?;
        Ok::<_, Error>(Salvage { masters, intents })
    }
    .await;
    db.close().await;
    read.map_err(|error| {
        error_base::translate::<Error, Error>(
            error,
            ErrorKind::SchemaMismatch,
            "client database does not match and its registry cannot be read",
        )
    })
}

async fn write_salvage(db: &SqliteDb, salvage: &Salvage) -> Result<(), Error> {
    let mut tx = db.pool().begin_with("BEGIN IMMEDIATE").await.sql()?;
    for record in &salvage.masters {
        registry::upsert(&mut tx, record).await?;
    }
    for intent in &salvage.intents {
        outbox::insert_salvaged(&mut tx, intent).await?;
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
