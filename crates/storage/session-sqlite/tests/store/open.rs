//! Construction: pragmas, application id, migrations, create, close, Debug, auto traits.
use std::sync::Arc;

use hn_code_session_sqlite::{SqliteSessionDb, SqliteSessionStore, re_exports::PragmaReport};
use session::{ErrorKind, OpenMode, Session, SessionDb, SessionEntity, SessionStore};
use storage_base::{OpenMode as StorageMode, Pragmas, open_sqlite};
use tempfile::TempDir;

use crate::support::{Fixture, Ids, MIGRATOR, at, instance, kind_of, seed};

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SqliteSessionStore>();
    assert_send_sync::<SqliteSessionDb>();
    assert_send_sync::<Arc<dyn SessionStore>>();
    assert_send_sync::<Box<dyn SessionDb>>();
};

fn assert_session_pragmas(report: &PragmaReport) {
    assert!(report.wal);
    assert!(report.foreign_keys);
    assert_eq!(report.synchronous, 2);
    assert_eq!(report.busy_timeout_ms, 5000);
    assert_eq!(report.journal_size_limit, 64 * 1024 * 1024);
    assert!(!report.trusted_schema);
    assert_eq!(report.application_id, 0x5441_5553);
}

#[tokio::test]
async fn every_construction_path_reads_back_the_session_pragmas() {
    let fixture = Fixture::new().await;
    for report in fixture.db.pragma_reports().await.expect("pragmas") {
        assert_session_pragmas(&report);
    }
    for mode in [OpenMode::Writer, OpenMode::ReadOnly] {
        let db = SqliteSessionStore::open(&fixture.path, mode)
            .await
            .expect("reopen");
        for report in db.pragma_reports().await.expect("pragmas") {
            assert_session_pragmas(&report);
        }
        db.close().await;
    }
}

#[tokio::test]
async fn store_is_usable_as_a_port_trait_object() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("session.db");
    let store: Arc<dyn SessionStore> = Arc::new(SqliteSessionStore::new());
    let (genesis, _) = Session::create(&seed(), &mut Ids::default())
        .unwrap()
        .into_parts();
    let db = store
        .create(&path, seed().meta(), genesis)
        .await
        .expect("create");
    assert_eq!(db.meta().await.expect("meta"), seed().meta());
    drop(db);
    let db = store.open(&path, OpenMode::ReadOnly).await.expect("open");
    assert_eq!(db.meta().await.expect("meta"), seed().meta());
}

#[tokio::test]
async fn concurrent_creates_have_one_owner_and_keep_the_winner() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("session.db");
    let (genesis, _) = Session::create(&seed(), &mut Ids::default())
        .unwrap()
        .into_parts();
    let store = SqliteSessionStore::new();
    let (first, second) = tokio::join!(
        store.create(&path, seed().meta(), genesis.clone()),
        store.create(&path, seed().meta(), genesis),
    );
    assert_eq!(
        (if first.is_ok() { 1 } else { 0 }) + (if second.is_ok() { 1 } else { 0 }),
        1
    );
    let loser = if first.is_err() {
        first.err().expect("first error")
    } else {
        second.err().expect("second error")
    };
    assert!(matches!(loser.kind(), ErrorKind::Conflict { .. }));
    let db = SqliteSessionStore::open(&path, OpenMode::ReadOnly)
        .await
        .expect("winner remains openable");
    assert_eq!(db.meta().await.expect("meta"), seed().meta());
    db.close().await;
}

#[tokio::test]
async fn a_database_of_another_kind_is_a_schema_mismatch() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("master.db");
    let foreign = open_sqlite(&path, StorageMode::Create, &Pragmas::master(), &MIGRATOR)
        .await
        .expect("create foreign database");
    foreign.close().await;
    for mode in [OpenMode::Writer, OpenMode::ReadOnly] {
        assert_eq!(
            kind_of(SqliteSessionStore::open(&path, mode).await),
            ErrorKind::SchemaMismatch
        );
    }
}

#[tokio::test]
async fn an_extra_applied_migration_is_a_schema_mismatch() {
    let fixture = Fixture::new().await;
    let raw = fixture.raw().await;
    sqlx::query!(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (9999, 'from the future', 1, x'00', 0)"
    )
    .execute(raw.pool())
    .await
    .expect("insert migration");
    raw.close().await;
    fixture.db.close().await;
    for mode in [OpenMode::Writer, OpenMode::ReadOnly] {
        assert_eq!(
            kind_of(SqliteSessionStore::open(&fixture.path, mode).await),
            ErrorKind::SchemaMismatch
        );
    }
}

#[tokio::test]
async fn a_changed_migration_checksum_is_a_schema_mismatch() {
    let fixture = Fixture::new().await;
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE _sqlx_migrations SET checksum = x'00'")
        .execute(raw.pool())
        .await
        .expect("change checksum");
    raw.close().await;
    fixture.db.close().await;
    assert_eq!(
        kind_of(SqliteSessionStore::open(&fixture.path, OpenMode::Writer).await),
        ErrorKind::SchemaMismatch
    );
}

#[tokio::test]
async fn a_missing_file_is_not_found() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("session.db");
    for mode in [OpenMode::Writer, OpenMode::ReadOnly] {
        assert_eq!(
            kind_of(SqliteSessionStore::open(&path, mode).await),
            ErrorKind::NotFound {
                entity: SessionEntity::Session
            }
        );
    }
    assert!(!path.exists());
}

#[tokio::test]
async fn create_on_a_path_holding_a_database_conflicts_and_keeps_it() {
    let fixture = Fixture::new().await;
    let (genesis, _) = Session::create(&seed(), &mut Ids::default())
        .unwrap()
        .into_parts();
    let result = SqliteSessionStore::create(&fixture.path, seed().meta(), genesis).await;
    assert!(matches!(
        kind_of(result),
        ErrorKind::Conflict {
            entity: SessionEntity::Session,
            field: "path",
            ..
        }
    ));
    assert_eq!(fixture.db.meta().await.expect("meta"), seed().meta());
}

#[tokio::test]
async fn a_failed_create_leaves_no_file_behind() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("session.db");
    // A commit that expects a head cannot be a genesis.
    let mut ids = Ids::default();
    let (_, session) = Session::create(&seed(), &mut ids).unwrap().into_parts();
    let by = session::re_exports::Attribution {
        by: session::re_exports::Actor::Master,
        at: at(5),
    };
    let not_genesis = session
        .set_title(
            session::re_exports::ItemId::from_bytes([9; 16]),
            session::re_exports::Title::new("x").unwrap(),
            by,
            None,
            &mut ids,
        )
        .unwrap()
        .into_parts()
        .0;
    let result = SqliteSessionStore::create(&path, seed().meta(), not_genesis).await;
    assert!(matches!(kind_of(result), ErrorKind::Conflict { .. }));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn writes_on_a_read_only_database_fail_without_changing_anything() {
    let fixture = Fixture::new().await;
    let db = SqliteSessionStore::open(&fixture.path, OpenMode::ReadOnly)
        .await
        .expect("open read-only");
    assert_eq!(
        kind_of(db.acquire(instance(9), at(3)).await),
        ErrorKind::Database
    );
    db.close().await;
    fixture.assert_reloads().await;
}

#[tokio::test]
async fn acquire_moves_the_fence_and_close_clean_ends_the_activation() {
    let fixture = Fixture::new().await;
    assert_eq!(fixture.lease.fence().get(), 1);
    assert!(fixture.lease.prior_clean(), "create leaves the lease clean");
    fixture.db.close_clean(&fixture.lease).await.expect("close");
    assert_eq!(kind_of(fixture.db.meta().await), ErrorKind::Database);

    let db = SqliteSessionStore::open(&fixture.path, OpenMode::Writer)
        .await
        .expect("reopen");
    let lease = db.acquire(instance(2), at(5)).await.expect("acquire");
    assert_eq!(lease.fence().get(), 2);
    assert!(lease.prior_clean());
    let lease = db.acquire(instance(3), at(6)).await.expect("acquire");
    assert_eq!(lease.fence().get(), 3);
    assert!(!lease.prior_clean(), "the previous holder never closed");
    db.close().await;
}

#[tokio::test]
async fn debug_is_useful_and_hides_pool_internals() {
    let fixture = Fixture::new().await;
    let text = format!("{:?}", fixture.db);
    assert!(text.contains("SqliteSessionDb"));
    assert!(text.contains("session.db"));
    assert!(!text.contains("Pool"));
}
