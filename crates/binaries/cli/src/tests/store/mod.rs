//! `client.db` access, master and device selection, cached listings and warnings.
use crate::prelude::*;

use std::time::Duration;

use client_runtime::LocalStoreOperation;
use client_runtime::re_exports::{ClientRegistry, MasterState, RegistryRecord, Timestamp};
use client_state::re_exports::{DeviceId, ProjectId, SessionId};
use client_state::view::{
    Actor, DeviceInfoView, DeviceKind, Q, SessionRow, SessionStatus, TitleSource, ViewSource,
};

use crate::args::SessionsLs;
use crate::client::{local_store_warning, operation_name, select};
use crate::commands::devices::pick_device;
use crate::commands::listing::cached;
use crate::config::Settings;
use crate::store::{StartConnect, Store};

fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(1_700_000_000_000 + millis).unwrap()
}

fn record(byte: u8, label: &str) -> RegistryRecord {
    RegistryRecord {
        master_key: [byte; 32],
        label: label.to_owned(),
        endpoints: vec![format!("ws://127.0.0.{byte}:7777")],
        credential_alias: format!("master-{byte:02x}"),
        device_id: DeviceId::from_bytes([byte.wrapping_add(100); 32]),
        auto_connect: true,
        state: MasterState::Active,
        added_at: at(i64::from(byte)),
        last_ready_at: None,
    }
}

fn settings(dir: &std::path::Path) -> Settings {
    Settings::resolve(Some(dir.join("config")), Duration::from_secs(1)).unwrap()
}

#[test]
fn master_selection_by_label_or_id_prefix() {
    let home = record(1, "home");
    let work = record(2, "work");
    let both = [home.clone(), work.clone()];
    assert_eq!(
        select(std::slice::from_ref(&home), None).unwrap(),
        home.master_id()
    );
    assert_eq!(select(&both, Some("work")).unwrap(), work.master_id());
    let prefix: String = home.master_id().to_string().chars().take(12).collect();
    assert_eq!(select(&both, Some(&prefix)).unwrap(), home.master_id());
    for (records, wanted) in [
        (&both[..], None),
        (&[][..], None),
        (&both[..], Some("nope")),
    ] {
        assert_eq!(
            select(records, wanted).unwrap_err().kind(),
            ErrorKind::Usage
        );
    }
}

#[test]
fn store_creates_a_private_client_db_and_sets_auto_connect() {
    let dir = tempfile::tempdir().unwrap();
    let settings = settings(dir.path());
    let store = Store::open(&settings).unwrap();
    assert!(store.masters().unwrap().is_empty(), "a new file is empty");
    let home = record(1, "home");
    registry_port(&store).upsert_master(&home).unwrap();
    let changed = store.set_auto_connect(home.master_id(), false).unwrap();
    assert!(!changed.auto_connect);
    store.close();
    let reopened = Store::open(&settings).unwrap();
    let records = reopened.masters().unwrap();
    assert_eq!(records.len(), 1);
    assert!(!records[0].auto_connect, "the change is stored");
    assert_eq!(records[0].label, "home", "the rest of the entry stays");
    let unknown = reopened
        .set_auto_connect(record(2, "work").master_id(), true)
        .unwrap_err();
    assert_eq!(unknown.kind(), ErrorKind::Usage);
    reopened.close();
    assert!(settings.client_db_path().exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(settings.dir())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "config directory is private: {mode:o}");
    }
}

/// The registry port of the store, for seeding a record.
fn registry_port(store: &Store) -> std::sync::Arc<dyn ClientRegistry> {
    store
        .runtime_stores(StartConnect::Registered)
        .registry
        .expect("the store backs the registry")
}

#[test]
fn a_focused_start_masks_auto_connect_of_other_masters_without_storing_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&settings(dir.path())).unwrap();
    let home = record(1, "home");
    let work = record(2, "work");
    let mut lazy = record(3, "lazy");
    lazy.auto_connect = false;
    for entry in [&home, &work, &lazy] {
        registry_port(&store).upsert_master(entry).unwrap();
    }
    let auto = |start| {
        let mut seen: Vec<(String, bool)> = store
            .runtime_stores(start)
            .registry
            .unwrap()
            .masters()
            .unwrap()
            .into_iter()
            .map(|record| (record.label, record.auto_connect))
            .collect();
        seen.sort();
        seen
    };
    let owned = |pairs: [(&str, bool); 3]| pairs.map(|(label, on)| (label.to_owned(), on)).to_vec();
    assert_eq!(
        auto(StartConnect::Only(Some(work.master_id()))),
        owned([("home", false), ("lazy", false), ("work", true)])
    );
    assert_eq!(
        auto(StartConnect::Only(Some(lazy.master_id()))),
        owned([("home", false), ("lazy", false), ("work", false)]),
        "focus never turns connect-on-start on"
    );
    assert_eq!(
        auto(StartConnect::Only(None)),
        owned([("home", false), ("lazy", false), ("work", false)]),
        "an unmatched --master connects nothing"
    );
    assert_eq!(
        auto(StartConnect::Registered),
        owned([("home", true), ("lazy", false), ("work", true)]),
        "the stored setting is unchanged"
    );
    store.close();
}

#[test]
fn a_damaged_client_db_is_rebuilt_without_masters() {
    let dir = tempfile::tempdir().unwrap();
    let settings = settings(dir.path());
    std::fs::create_dir_all(settings.dir()).unwrap();
    std::fs::write(
        settings.client_db_path(),
        "not a database at all, just text",
    )
    .unwrap();
    let store = Store::open(&settings).unwrap();
    assert!(store.masters().unwrap().is_empty());
    store.close();
}

#[test]
fn a_database_of_another_kind_is_a_local_store_error_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    let settings = settings(dir.path());
    Store::open(&settings).unwrap().close();
    let path = settings.client_db_path();
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[68..72].copy_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
    std::fs::write(&path, &bytes).unwrap();
    let error = Store::open(&settings).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalStore);
    assert!(error.message().contains("client.db"), "{}", error.message());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        bytes,
        "the file is left alone"
    );
}

fn device(byte: u8, name: &str) -> DeviceInfoView {
    DeviceInfoView {
        id: DeviceId::from_bytes([byte; 32]),
        name: name.to_owned(),
        kind: DeviceKind::Cli,
        paired_at: at(0),
        paired_via: None,
        last_seen: at(1),
        revoked_at: None,
        revoked_by: None,
        this_device: false,
    }
}

#[test]
fn device_selection_by_name_or_id_prefix() {
    let laptop = device(0x11, "laptop");
    let phone = device(0x12, "phone");
    let both = [laptop.clone(), phone.clone()];
    assert_eq!(pick_device(&both, "phone").unwrap(), phone.id);
    assert_eq!(pick_device(&both, "1111").unwrap(), laptop.id);
    for wanted in ["tablet", "1"] {
        assert_eq!(
            pick_device(&both, wanted).unwrap_err().kind(),
            ErrorKind::Usage,
            "{wanted}"
        );
    }
}

fn row(byte: u8, project: ProjectId, archived: bool) -> SessionRow {
    SessionRow {
        id: Q::new(
            record(1, "home").master_id(),
            SessionId::from_bytes([byte; 16]),
        ),
        project,
        title: format!("session {byte}"),
        title_source: TitleSource::User,
        status: SessionStatus::Idle,
        archived,
        unavailable: false,
        last_activity: at(i64::from(byte)),
        head_seq: 1,
        queued: 0,
        pending_approvals: 0,
        oldest_approval: None,
        created_by: Actor::Master,
        created_at: at(0),
    }
}

#[test]
fn cached_listing_applies_the_project_archive_and_limit_filters() {
    let hn_code = ProjectId::from_bytes([1; 16]);
    let other = ProjectId::from_bytes([2; 16]);
    let rows = [
        row(1, hn_code, false),
        row(2, other, false),
        row(3, hn_code, true),
        row(4, hn_code, false),
    ];
    let args = |project, archived, limit| SessionsLs {
        project,
        archived,
        limit,
    };
    let all = cached(Vec::new(), &rows, &args(None, false, 50));
    assert_eq!(all.source, ViewSource::Cache);
    assert_eq!(all.sessions.len(), 3, "archived rows are left out");
    assert!(!all.more);
    let hn_code_only = cached(Vec::new(), &rows, &args(Some(hn_code), true, 2));
    assert_eq!(hn_code_only.sessions.len(), 2);
    assert!(hn_code_only.more, "a third hn-code row did not fit");
    assert!(
        hn_code_only
            .sessions
            .iter()
            .all(|row| row.project == hn_code)
    );
}

#[test]
fn local_store_warnings_name_the_operation_and_master() {
    assert_eq!(
        local_store_warning(Some("home"), LocalStoreOperation::CacheWrite, "disk full"),
        "warning: writing the offline cache failed for home: disk full"
    );
    assert_eq!(
        local_store_warning(None, LocalStoreOperation::QueueFull, "store queue is full"),
        "warning: queueing a local write failed: store queue is full"
    );
    assert_eq!(
        operation_name(LocalStoreOperation::CacheWrite),
        "cache_write"
    );
}
