//! Construction: pragmas, application id, migrations, Debug and auto traits.
use std::sync::Arc;

use catalog::{CatalogEntity, ErrorKind, MasterStore};
use hn_code_master_sqlite::{SqliteMasterStore, re_exports::PragmaReport};
use storage_base::{OpenMode, Pragmas, open_sqlite};
use tempfile::TempDir;

use crate::support::{Fixture, MIGRATOR, kind_of, new_master};

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SqliteMasterStore>();
    assert_send_sync::<Arc<dyn MasterStore>>();
};

fn assert_master_pragmas(report: &PragmaReport) {
    assert!(report.wal);
    assert!(report.foreign_keys);
    assert_eq!(report.synchronous, 2);
    assert_eq!(report.busy_timeout_ms, 5000);
    assert_eq!(report.journal_size_limit, 64 * 1024 * 1024);
    assert!(!report.trusted_schema);
    assert_eq!(report.application_id, 0x5441_554D);
}

#[tokio::test]
async fn every_open_mode_reads_back_the_master_pragmas() {
    let fixture = Fixture::empty().await;
    for report in fixture.store.pragma_reports().await.expect("pragmas") {
        assert_master_pragmas(&report);
    }
    for mode in [OpenMode::Existing, OpenMode::ReadOnly] {
        let store = SqliteMasterStore::open(&fixture.path, mode)
            .await
            .expect("reopen");
        for report in store.pragma_reports().await.expect("pragmas") {
            assert_master_pragmas(&report);
        }
        store.close().await;
    }
}

#[tokio::test]
async fn store_is_usable_as_a_port_trait_object() {
    let fixture = Fixture::empty().await;
    let store: Arc<dyn MasterStore> = Arc::new(fixture.store.clone());
    assert!(store.load_master().await.expect("load").is_none());
    store.initialize_master(new_master()).await.expect("init");
    assert!(store.load_master().await.expect("load").is_some());
}

#[tokio::test]
async fn a_database_of_another_kind_is_a_schema_mismatch() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("session.db");
    let foreign = open_sqlite(&path, OpenMode::Create, &Pragmas::session(), &MIGRATOR)
        .await
        .expect("create foreign database");
    foreign.close().await;
    for mode in [OpenMode::Create, OpenMode::Existing, OpenMode::ReadOnly] {
        assert_eq!(
            kind_of(SqliteMasterStore::open(&path, mode).await),
            ErrorKind::SchemaMismatch
        );
    }
}

#[tokio::test]
async fn an_unknown_applied_migration_is_a_schema_mismatch() {
    let fixture = Fixture::empty().await;
    let raw = fixture.raw().await;
    sqlx::query!(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (9999, 'from the future', 1, x'00', 0)"
    )
    .execute(raw.pool())
    .await
    .expect("insert migration");
    raw.close().await;
    fixture.store.close().await;
    for mode in [OpenMode::Existing, OpenMode::ReadOnly] {
        assert_eq!(
            kind_of(SqliteMasterStore::open(&fixture.path, mode).await),
            ErrorKind::SchemaMismatch
        );
    }
}

#[tokio::test]
async fn a_changed_migration_checksum_is_a_schema_mismatch() {
    let fixture = Fixture::empty().await;
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE _sqlx_migrations SET checksum = x'00'")
        .execute(raw.pool())
        .await
        .expect("change checksum");
    raw.close().await;
    fixture.store.close().await;
    assert_eq!(
        kind_of(SqliteMasterStore::open(&fixture.path, OpenMode::Existing).await),
        ErrorKind::SchemaMismatch
    );
}

#[tokio::test]
async fn a_missing_file_is_not_found_unless_creating() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("master.db");
    for mode in [OpenMode::Existing, OpenMode::ReadOnly] {
        assert_eq!(
            kind_of(SqliteMasterStore::open(&path, mode).await),
            ErrorKind::NotFound {
                entity: CatalogEntity::Master
            }
        );
    }
}

#[tokio::test]
async fn writes_on_a_read_only_store_fail_without_changing_anything() {
    let fixture = Fixture::empty().await;
    let store = SqliteMasterStore::open(&fixture.path, OpenMode::ReadOnly)
        .await
        .expect("open read-only");
    assert_eq!(
        kind_of(store.initialize_master(new_master()).await),
        ErrorKind::Database
    );
    assert!(fixture.store.load_master().await.expect("load").is_none());
    store.close().await;
}

#[tokio::test]
async fn closed_store_reports_an_error_instead_of_panicking() {
    let fixture = Fixture::empty().await;
    fixture.store.close().await;
    assert_eq!(
        kind_of(fixture.store.load_master().await),
        ErrorKind::Database
    );
}

#[tokio::test]
async fn store_debug_is_useful_and_hides_pool_internals() {
    let fixture = Fixture::empty().await;
    let text = format!("{:?}", fixture.store);
    assert!(text.contains("SqliteMasterStore"));
    assert!(text.contains("master.db"));
    assert!(!text.contains("Pool"));
}

#[tokio::test]
async fn reopening_keeps_state_and_boot_epoch_counts_up() {
    let fixture = Fixture::new().await;
    assert_eq!(fixture.store.begin_boot().await.expect("boot").get(), 1);
    fixture.store.close().await;
    let store = SqliteMasterStore::open(&fixture.path, OpenMode::Existing)
        .await
        .expect("reopen");
    assert_eq!(store.begin_boot().await.expect("boot").get(), 2);
    store.close().await;
}

#[tokio::test]
async fn master_singleton_cannot_be_initialized_twice() {
    let fixture = Fixture::new().await;
    assert_eq!(
        kind_of(fixture.store.initialize_master(new_master()).await),
        ErrorKind::Conflict {
            entity: CatalogEntity::Master,
            field: "master_id"
        }
    );
}

#[tokio::test]
async fn operations_before_first_start_report_a_missing_master() {
    let fixture = Fixture::empty().await;
    let missing = ErrorKind::NotFound {
        entity: CatalogEntity::Master,
    };
    assert_eq!(kind_of(fixture.store.begin_boot().await), missing);
    assert_eq!(kind_of(fixture.store.feed_position().await), missing);
}

#[tokio::test]
async fn master_row_with_a_foreign_fingerprint_is_corrupt() {
    let fixture = Fixture::new().await;
    let raw = fixture.raw().await;
    sqlx::query!("UPDATE master_metadata SET master_id = zeroblob(32)")
        .execute(raw.pool())
        .await
        .expect("tamper");
    assert!(matches!(
        kind_of(fixture.store.load_master().await),
        ErrorKind::Corrupt {
            entity: CatalogEntity::Master,
            ..
        }
    ));
}
