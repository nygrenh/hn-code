use crate::prelude::*;
use sqlx::SqlStr;
use sqlx::migrate::{Migration, MigrationType, Migrator};
use std::{borrow::Cow, path::PathBuf};
use tempfile::TempDir;

const M1: &str = "CREATE TABLE t (id INTEGER PRIMARY KEY NOT NULL);";
const M2: &str = "CREATE TABLE u (id INTEGER PRIMARY KEY NOT NULL);";

fn migrator(count: i64) -> Migrator {
    let all = [(1, "t", M1), (2, "u", M2)];
    let migrations = all
        .into_iter()
        .filter(|(version, ..)| *version <= count)
        .map(|(version, name, sql)| {
            Migration::new(
                version,
                Cow::Borrowed(name),
                MigrationType::Simple,
                SqlStr::from_static(sql),
                false,
            )
        })
        .collect();
    Migrator {
        migrations: Cow::Owned(migrations),
        ..Migrator::DEFAULT
    }
}

fn db_path() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    (dir, path)
}

fn expect_err<T>(result: Result<T, Error>) -> Error {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(error) => error,
    }
}

async fn assert_pragmas(db: &SqliteDb, pragmas: &Pragmas) {
    let report = db.pragma_report().await.unwrap();
    assert!(report.wal);
    assert!(report.foreign_keys);
    assert!(!report.trusted_schema);
    assert_eq!(report.busy_timeout_ms, 5000);
    assert_eq!(
        report.application_id,
        i64::from(pragmas.application_id().get())
    );
    let expected = match pragmas.synchronous() {
        Synchronous::Full => 2,
        Synchronous::Normal => 1,
    };
    assert_eq!(report.synchronous, expected);
}

#[tokio::test]
async fn create_mode_reads_back_all_pragmas_for_each_preset() {
    for pragmas in [Pragmas::master(), Pragmas::session(), Pragmas::client()] {
        let (_dir, path) = db_path();
        let db = open_sqlite(&path, OpenMode::Create, &pragmas, &migrator(1))
            .await
            .unwrap();
        assert_pragmas(&db, &pragmas).await;
        db.close().await;
    }
}

#[tokio::test]
async fn pragmas_apply_to_every_pooled_connection() {
    let (_dir, path) = db_path();
    let pragmas = Pragmas::session().with_max_connections(3);
    let db = open_sqlite(&path, OpenMode::Create, &pragmas, &migrator(1))
        .await
        .unwrap();
    let held = [
        db.pool().acquire().await.unwrap(),
        db.pool().acquire().await.unwrap(),
        db.pool().acquire().await.unwrap(),
    ];
    drop(held);
    assert_pragmas(&db, &pragmas).await;
    db.close().await;
}

#[tokio::test]
async fn existing_mode_reads_back_pragmas() {
    let (_dir, path) = db_path();
    let pragmas = Pragmas::master();
    open_sqlite(&path, OpenMode::Create, &pragmas, &migrator(1))
        .await
        .unwrap()
        .close()
        .await;
    let db = open_sqlite(&path, OpenMode::Existing, &pragmas, &migrator(2))
        .await
        .unwrap();
    assert_pragmas(&db, &pragmas).await;
    db.close().await;
}

#[tokio::test]
async fn read_only_mode_reads_back_pragmas() {
    let (_dir, path) = db_path();
    let pragmas = Pragmas::client();
    open_sqlite(&path, OpenMode::Create, &pragmas, &migrator(2))
        .await
        .unwrap()
        .close()
        .await;
    let db = open_sqlite(&path, OpenMode::ReadOnly, &pragmas, &migrator(2))
        .await
        .unwrap();
    assert_pragmas(&db, &pragmas).await;
    db.close().await;
}

#[tokio::test]
async fn read_only_mode_rejects_writes() {
    let (_dir, path) = db_path();
    let pragmas = Pragmas::session();
    open_sqlite(&path, OpenMode::Create, &pragmas, &migrator(1))
        .await
        .unwrap()
        .close()
        .await;
    let db = open_sqlite(&path, OpenMode::ReadOnly, &pragmas, &migrator(1))
        .await
        .unwrap();
    let result = sqlx::query!("CREATE TABLE w (id INTEGER)")
        .execute(db.pool())
        .await;
    let message = result.unwrap_err().to_string();
    assert!(message.contains("readonly"), "{message}");
    db.close().await;
}

#[tokio::test]
async fn read_only_mode_rejects_pending_migrations() {
    let (_dir, path) = db_path();
    let pragmas = Pragmas::session();
    open_sqlite(&path, OpenMode::Create, &pragmas, &migrator(1))
        .await
        .unwrap()
        .close()
        .await;
    let error = expect_err(open_sqlite(&path, OpenMode::ReadOnly, &pragmas, &migrator(2)).await);
    assert_eq!(error.kind(), ErrorKind::SchemaMismatch);
}

#[tokio::test]
async fn existing_and_read_only_modes_reject_missing_file() {
    let (_dir, path) = db_path();
    for mode in [OpenMode::Existing, OpenMode::ReadOnly] {
        let error = expect_err(open_sqlite(&path, mode, &Pragmas::session(), &migrator(1)).await);
        assert_eq!(error.kind(), ErrorKind::NotFound);
    }
    assert!(!path.exists(), "a failed open must not create the file");
}

#[tokio::test]
async fn wrong_application_id_is_schema_mismatch_in_every_mode() {
    let (_dir, path) = db_path();
    open_sqlite(&path, OpenMode::Create, &Pragmas::master(), &migrator(1))
        .await
        .unwrap()
        .close()
        .await;
    for mode in [OpenMode::Create, OpenMode::Existing, OpenMode::ReadOnly] {
        let error = expect_err(open_sqlite(&path, mode, &Pragmas::session(), &migrator(1)).await);
        assert_eq!(error.kind(), ErrorKind::SchemaMismatch, "{mode:?}");
    }
}

#[tokio::test]
async fn unknown_applied_migration_is_schema_mismatch() {
    let (_dir, path) = db_path();
    let pragmas = Pragmas::session();
    open_sqlite(&path, OpenMode::Create, &pragmas, &migrator(2))
        .await
        .unwrap()
        .close()
        .await;
    for mode in [OpenMode::Existing, OpenMode::ReadOnly] {
        let error = expect_err(open_sqlite(&path, mode, &pragmas, &migrator(1)).await);
        assert_eq!(error.kind(), ErrorKind::SchemaMismatch, "{mode:?}");
    }
}

#[tokio::test]
async fn changed_migration_checksum_is_schema_mismatch() {
    let (_dir, path) = db_path();
    let pragmas = Pragmas::session();
    open_sqlite(&path, OpenMode::Create, &pragmas, &migrator(1))
        .await
        .unwrap()
        .close()
        .await;
    let changed = Migrator {
        migrations: Cow::Owned(vec![Migration::new(
            1,
            Cow::Borrowed("t"),
            MigrationType::Simple,
            SqlStr::from_static("CREATE TABLE t (id INTEGER PRIMARY KEY NOT NULL, x TEXT);"),
            false,
        )]),
        ..Migrator::DEFAULT
    };
    for mode in [OpenMode::Existing, OpenMode::ReadOnly] {
        let error = expect_err(open_sqlite(&path, mode, &pragmas, &changed).await);
        assert_eq!(error.kind(), ErrorKind::SchemaMismatch, "{mode:?}");
    }
}

#[tokio::test]
async fn create_on_non_hn_code_sqlite_file_is_schema_mismatch() {
    let (_dir, path) = db_path();
    let plain = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::query!("CREATE TABLE other (id INTEGER)")
        .execute(&plain)
        .await
        .unwrap();
    plain.close().await;
    let error =
        expect_err(open_sqlite(&path, OpenMode::Create, &Pragmas::session(), &migrator(1)).await);
    assert_eq!(error.kind(), ErrorKind::SchemaMismatch);
}

#[test]
fn application_id_rejects_zero_and_keeps_other_values() {
    assert_eq!(ApplicationId::new(0), None);
    assert_eq!(ApplicationId::new(7).map(ApplicationId::get), Some(7));
}

/// SQLite cannot report this flag, so check which libc call the linked library imports.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn bundled_sqlite_commits_with_fdatasync() {
    use object::{Object, ObjectSymbol};

    let binary = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let file = object::File::parse(&*binary).unwrap();
    let imports = |name| {
        file.dynamic_symbols()
            .any(|symbol| symbol.is_undefined() && symbol.name() == Ok(name))
    };
    assert!(
        !imports("fsync"),
        "sqlite was built without the LIBSQLITE3_FLAGS of .cargo/config.toml"
    );
    assert!(imports("fdatasync"), "sqlite is not linked in");
}
