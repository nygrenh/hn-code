//! Fixtures: a real store in a temp dir, removed when the fixture drops.
use std::{
    fmt::Debug,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use catalog::{
    Actor, BranchName, CommandDigest, CommandKind, CreateSessionBegin, CreateSessionFinish, Device,
    DeviceKind, DeviceName, DeviceStaticPub, Error, ErrorKind, HeadSeq, IdempotencyClaim,
    IdempotencyCompletion, IdempotencyOutcome, IdempotencyRef, IdempotentWrite, InviteCodeHash,
    InviteCodeSalt, InviteLabel, InviteTtl, KeyStoreBackend, MasterDisplayName, MasterMetadata,
    MasterStore, NewDevice, NewInvite, NewMaster, PageLimit, Project, ProjectName, ProjectSlug,
    QueuedCount, RedeemInvite, RedeemOutcome, RegisterProject, RepoPath, SessionIndexEntry,
    SessionMode, SessionStatus, SessionSummary, SessionTitle, SummaryVersion, TitleSource,
};
use hn_code_master_sqlite::SqliteMasterStore;
use id_base::{IdempotencyKey, InviteId, ProjectId, SessionId};
use sqlx::migrate::Migrator;
use storage_base::{OpenMode, Pragmas, SqliteDb, open_sqlite};
use tempfile::TempDir;
use time_base::Timestamp;

pub const NOW: i64 = 1_800_000_000_000;
pub const MASTER_PUB: [u8; 32] = [7; 32];

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

pub struct Fixture {
    pub store: SqliteMasterStore,
    pub path: PathBuf,
    next_key: AtomicU32,
    _dir: TempDir,
}

impl Fixture {
    /// An opened store with no master singleton.
    pub async fn empty() -> Self {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("master.db");
        let store = SqliteMasterStore::open(&path, OpenMode::Create)
            .await
            .expect("open store");
        Self {
            store,
            path,
            next_key: AtomicU32::new(1),
            _dir: dir,
        }
    }

    /// An opened store with its master singleton.
    pub async fn new() -> Self {
        let fixture = Self::empty().await;
        fixture
            .store
            .initialize_master(new_master())
            .await
            .expect("initialize master");
        fixture
    }

    /// A second connection for tampering and for raw constraint checks.
    pub async fn raw(&self) -> SqliteDb {
        open_sqlite(
            &self.path,
            OpenMode::Existing,
            &Pragmas::master(),
            &MIGRATOR,
        )
        .await
        .expect("open raw database")
    }

    /// A claim under a fresh key.
    pub fn claim(&self) -> IdempotencyClaim {
        let counter = self.next_key.fetch_add(1, Ordering::Relaxed);
        let mut key = [0_u8; 16];
        for (slot, byte) in key.iter_mut().zip(counter.to_be_bytes()) {
            *slot = byte;
        }
        claim_with(key, 1)
    }

    /// A finished-command record under a fresh key.
    pub fn write(&self) -> IdempotentWrite {
        IdempotentWrite {
            claim: self.claim(),
            outcome: outcome(b"stored"),
        }
    }

    pub async fn project(&self, n: u8) -> Project {
        self.store
            .register_project(register(n), self.write())
            .await
            .expect("register project")
    }

    /// Runs create tx1 and returns the row with its claim.
    pub async fn creating(
        &self,
        project: ProjectId,
        n: u8,
    ) -> (SessionIndexEntry, IdempotencyClaim) {
        let claim = self.claim();
        let entry = self
            .store
            .create_session_begin(CreateSessionBegin {
                session_id: session_id(n),
                project_id: project,
                summary: summary(n, 1, SessionStatus::Idle),
                created_by: Actor::Master,
                created_at: at(0),
                claim: claim.clone(),
            })
            .await
            .expect("create begin");
        (entry, claim)
    }

    /// Runs create tx1 and tx2.
    pub async fn session(&self, project: ProjectId, n: u8) -> SessionIndexEntry {
        let (_, claim) = self.creating(project, n).await;
        self.store
            .create_session_finish(CreateSessionFinish {
                session_id: session_id(n),
                summary: summary(n, 1, SessionStatus::Idle),
                completion: completion(&claim),
            })
            .await
            .expect("create finish")
    }

    /// Pairs device `n` through its own invite.
    pub async fn device(&self, n: u8) -> Device {
        self.store
            .create_invite(new_invite(n, NOW), None)
            .await
            .expect("create invite");
        match self
            .store
            .redeem_invite(redeem(n, hash(n), n))
            .await
            .expect("redeem invite")
        {
            RedeemOutcome::Paired(device) => device,
            RedeemOutcome::Rejected(rejection) => panic!("rejected: {rejection:?}"),
        }
    }

    pub async fn head(&self) -> i64 {
        self.store
            .feed_position()
            .await
            .expect("feed position")
            .head()
            .get()
    }

    pub async fn master(&self) -> MasterMetadata {
        self.store
            .load_master()
            .await
            .expect("load master")
            .expect("master exists")
    }
}

pub fn at(offset: i64) -> Timestamp {
    Timestamp::from_unix_millis(NOW + offset).expect("timestamp")
}

pub fn claim_with(key: [u8; 16], digest: u8) -> IdempotencyClaim {
    IdempotencyClaim {
        reference: IdempotencyRef {
            actor_key: catalog::ActorKey::from_bytes([3; 32]),
            key: IdempotencyKey::from_bytes(key),
        },
        command_kind: CommandKind::try_from("test_command").expect("command kind"),
        digest: CommandDigest::from_bytes([digest; 32]),
        created_at: at(0),
    }
}

pub fn completion(claim: &IdempotencyClaim) -> IdempotencyCompletion {
    IdempotencyCompletion {
        reference: claim.reference,
        outcome: outcome(b"finished"),
        completed_at: at(1),
    }
}

pub fn hash(n: u8) -> InviteCodeHash {
    InviteCodeHash::from_bytes([n; 32])
}

pub fn invite_id(n: u8) -> InviteId {
    InviteId::from_bytes([n; 16])
}

pub fn kind_of<T: Debug>(result: Result<T, Error>) -> ErrorKind {
    result.expect_err("operation must fail").kind()
}

pub fn limit(n: u16) -> PageLimit {
    PageLimit::try_from(n).expect("page limit")
}

pub fn new_invite(n: u8, created_at: i64) -> NewInvite {
    NewInvite {
        invite_id: invite_id(n),
        salt: InviteCodeSalt::from_bytes([n; 16]),
        code_hash: hash(n),
        label: InviteLabel::try_from("label").expect("label"),
        created_by: Actor::Master,
        created_at: Timestamp::from_unix_millis(created_at).expect("timestamp"),
        ttl: InviteTtl::try_from(Duration::from_secs(600)).expect("ttl"),
    }
}

pub fn new_master() -> NewMaster {
    NewMaster {
        static_pub: MASTER_PUB,
        key_store_backend: KeyStoreBackend::File,
        display_name: MasterDisplayName::try_from("master").expect("display name"),
        created_at: at(0),
    }
}

pub fn outcome(bytes: &[u8]) -> IdempotencyOutcome {
    IdempotencyOutcome::try_from(bytes.to_vec()).expect("outcome")
}

pub fn project_id(n: u8) -> ProjectId {
    ProjectId::from_bytes([n; 16])
}

pub fn redeem(invite: u8, presented: InviteCodeHash, device: u8) -> RedeemInvite {
    RedeemInvite {
        invite_id: invite_id(invite),
        presented,
        device: NewDevice {
            static_pub: DeviceStaticPub::from_bytes([device; 32]),
            name: DeviceName::try_from(format!("device {device}")).expect("device name"),
            kind: DeviceKind::Cli,
        },
        at: at(i64::from(device)),
    }
}

pub fn register(n: u8) -> RegisterProject {
    RegisterProject {
        project_id: project_id(n),
        name: ProjectName::try_from(format!("Project {n}")).expect("name"),
        slug: ProjectSlug::try_from(format!("project-{n}")).expect("slug"),
        repo_path: RepoPath::try_from(format!("/repo/{n}")).expect("path"),
        default_branch: BranchName::try_from("main").expect("branch"),
        by: Actor::Master,
        at: at(i64::from(n)),
    }
}

pub fn session_id(n: u8) -> SessionId {
    SessionId::from_bytes([n; 16])
}

pub fn summary(n: u8, version: i64, status: SessionStatus) -> SessionSummary {
    SessionSummary {
        title: SessionTitle::try_from(format!("Session {n}")).expect("title"),
        title_source: TitleSource::User,
        status,
        mode: SessionMode::Agent,
        default_profile: None,
        queued: QueuedCount::ZERO,
        last_activity_at: at(i64::from(n)),
        indexed_through: HeadSeq::try_from(version).expect("head seq"),
        summary_version: SummaryVersion::try_from(version).expect("version"),
    }
}
