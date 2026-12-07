//! Fixtures: a real `client.db` in a temp dir, removed when the fixture drops.
use std::future::Future;
use std::path::PathBuf;

use client_state::view::OutboxState;
use client_state::{
    CachedRecord, ClientRegistry, ErrorKind, MasterState, OwnerInstance, RegistryRecord,
    StoredIntent,
};
use event_records::{
    Actor, ChainLink, EncodedRecord, EventFlags, EventKind, EventRecord, ExtList, Mode, RecordMeta,
    SessionCreated,
};
use hn_code_client_cache_sqlite::{CacheLimits, SqliteClientCache};
use id_base::{DeviceId, EventId, IdempotencyKey, MasterId, ProjectId, SessionId};
use sqlx::migrate::Migrator;
use storage_base::{OpenMode, Pragmas, SqliteDb, open_sqlite};
use tempfile::TempDir;
use time_base::Timestamp;

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

pub const T0: i64 = 1_800_000_000_000;

pub struct Fixture {
    pub cache: SqliteClientCache,
    pub path: PathBuf,
    _dir: TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        Self::with_limits(CacheLimits::default())
    }

    pub fn with_limits(limits: CacheLimits) -> Self {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("client.db");
        let cache = SqliteClientCache::open_with(&path, limits).expect("open cache");
        Self {
            cache,
            path,
            _dir: dir,
        }
    }

    /// Another handle on the same file, as a second runtime (CLI and GUI) would hold.
    pub fn second(&self) -> SqliteClientCache {
        SqliteClientCache::open(&self.path).expect("open second handle")
    }

    /// Runs `work` on a raw connection, for tampering.
    pub fn raw<F, Fut, T>(&self, work: F) -> T
    where
        F: FnOnce(SqliteDb) -> Fut,
        Fut: Future<Output = T>,
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let db = open_sqlite(
                &self.path,
                OpenMode::Existing,
                &Pragmas::client(),
                &MIGRATOR,
            )
            .await
            .expect("open raw database");
            let value = work(db.clone()).await;
            db.close().await;
            value
        })
    }

    /// Registers master `n` and returns its id.
    pub fn master(&self, n: u8) -> MasterId {
        let record = registry_record(n);
        self.cache.upsert_master(&record).expect("register master");
        record.master_id()
    }
}

pub fn at(offset_ms: i64) -> Timestamp {
    Timestamp::from_unix_millis(T0 + offset_ms).expect("timestamp")
}

pub fn registry_record(n: u8) -> RegistryRecord {
    RegistryRecord {
        master_key: [n; 32],
        label: format!("master {n}"),
        endpoints: vec![
            format!("wss://m{n}.example:7443"),
            String::from("ws://10.0.0.1:7443"),
        ],
        credential_alias: format!("master-{n:02x}"),
        device_id: DeviceId::from_bytes([n.wrapping_add(100); 32]),
        auto_connect: true,
        state: MasterState::Active,
        added_at: at(i64::from(n)),
        last_ready_at: None,
    }
}

pub fn session(n: u8) -> SessionId {
    SessionId::from_bytes([n; 16])
}

pub fn owner(n: u8) -> OwnerInstance {
    OwnerInstance::from_bytes([n; 16])
}

pub fn intent(master: MasterId, n: u8) -> StoredIntent {
    StoredIntent {
        master,
        idempotency_key: IdempotencyKey::from_bytes([n; 16]),
        session: Some(session(1)),
        state: OutboxState::Pending,
        attempts: 0,
        created_at: at(0),
        payload: vec![n; 8],
    }
}

/// A valid chain of `len` records; `salt` varies the event ids, and so the hashes.
pub fn chain(session: SessionId, len: u8, salt: u8) -> Vec<CachedRecord> {
    let mut link = ChainLink::genesis(session);
    let mut records = Vec::new();
    for n in 0..len {
        let meta = RecordMeta {
            event_id: EventId::from_bytes([n.wrapping_add(salt); 16]),
            occurred_at: Timestamp::UNIX_EPOCH,
            actor: Actor::Master,
        };
        let record = if n == 0 {
            let body = SessionCreated {
                master_id: MasterId::from_bytes([9; 32]),
                project_id: ProjectId::from_bytes([3; 16]),
                mode: Mode::Ask,
                default_profile_id: None,
                ext: ExtList::empty(),
            };
            EventRecord::new(link, meta, &body.into())
        } else {
            EventRecord::new_test_kind(
                link,
                meta,
                EventKind::from_code(0xF001),
                EventFlags::NONE,
                vec![n, salt],
            )
        }
        .expect("valid record");
        let encoded = EncodedRecord::encode(record).expect("record fits");
        link =
            ChainLink::after(session, encoded.record().seq(), encoded.hash()).expect("next link");
        records.push(CachedRecord {
            seq: encoded.record().seq().get(),
            hash: encoded.hash(),
            bytes: encoded.into_bytes(),
        });
    }
    records
}

pub fn kind_of<T: std::fmt::Debug>(result: Result<T, client_state::Error>) -> ErrorKind {
    result.expect_err("call should fail").kind()
}

pub fn is_conflict<T: std::fmt::Debug>(result: Result<T, client_state::Error>) -> bool {
    matches!(kind_of(result), ErrorKind::PortConflict { .. })
}
