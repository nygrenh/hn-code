use client_state::{ClientRegistry, ErrorKind};
use hn_code_client_cache_sqlite::{OpenOutcome, SqliteClientCache};
use storage_base::{ApplicationId, OpenMode, Pragmas, open_sqlite};
use tempfile::TempDir;

use crate::support::{Fixture, MIGRATOR, kind_of};

#[test]
fn every_connection_has_the_client_pragmas() {
    let fixture = Fixture::new();
    assert_eq!(fixture.cache.outcome(), OpenOutcome::Opened);
    let report = fixture.cache.pragma_report().expect("pragmas");
    assert!(report.wal);
    assert!(report.foreign_keys);
    assert!(!report.trusted_schema);
    assert_eq!(report.synchronous, 1, "client.db uses synchronous=NORMAL");
    assert_eq!(
        report.application_id,
        i64::from(ApplicationId::CLIENT.get())
    );
}

#[test]
fn reopening_an_existing_file_keeps_its_contents() {
    let fixture = Fixture::new();
    let master = fixture.master(1);
    fixture.cache.close().expect("close");
    let reopened = SqliteClientCache::open(&fixture.path).expect("reopen");
    assert_eq!(reopened.outcome(), OpenOutcome::Opened);
    let masters = reopened.masters().expect("masters");
    assert_eq!(
        masters.first().map(client_state::RegistryRecord::master_id),
        Some(master)
    );
}

#[test]
fn calls_after_close_fail_as_port_errors() {
    let fixture = Fixture::new();
    let clone = fixture.cache.clone();
    fixture.cache.close().expect("close");
    fixture.cache.close().expect("close is idempotent");
    assert!(matches!(kind_of(clone.masters()), ErrorKind::Port { .. }));
    let error = clone.pragma_report().expect_err("closed");
    assert_eq!(error.kind(), hn_code_client_cache_sqlite::ErrorKind::Closed);
}

#[test]
fn a_database_of_another_kind_is_a_schema_mismatch_and_left_alone() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("client.db");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let db = open_sqlite(&path, OpenMode::Create, &Pragmas::master(), &MIGRATOR)
            .await
            .expect("create master-kind file");
        db.close().await;
    });
    let before = std::fs::read(&path).expect("read file");
    let error = SqliteClientCache::open(&path).expect_err("foreign file");
    assert_eq!(
        error.kind(),
        hn_code_client_cache_sqlite::ErrorKind::SchemaMismatch
    );
    assert_eq!(std::fs::read(&path).expect("read file"), before);
}

#[test]
fn debug_names_the_file_only() {
    let fixture = Fixture::new();
    let debug = format!("{:?}", fixture.cache);
    assert!(debug.contains("client.db"));
    assert!(debug.contains("Opened"));
}
