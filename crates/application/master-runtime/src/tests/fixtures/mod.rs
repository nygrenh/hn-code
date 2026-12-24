//! A data directory in a temp dir, real SQLite and file adapters, a fake provider.
use crate::prelude::*;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use agent::StaticToolRegistry;
use blobs_fs::{FileBlobStore, FsLimits};
use catalog::{
    Actor, KeyStoreBackend, MasterDisplayName, ModelName, ModelProfile, ProfileName, ProfileParams,
    Project, ProviderSettings, SessionIndexEntry,
};
use id_base::{IdempotencyKey, ProfileId, SessionId};
use key_store::{FileKeyStore, WriteOnlySecret};
use master_sqlite::{SqliteMasterStore, re_exports::OpenMode};
use runtime_base::{BlockingPool, BlockingPoolLimits};
use session::{OpenMode as SessionOpenMode, SessionDb, SessionStore};
use session_runtime::{ActorConfig, ActorConfigParts, EnqueueRequest};
use session_sqlite::SqliteSessionStore;
use tempfile::TempDir;
use tokio::time::{Instant, sleep, timeout};
use work_queue::{
    Delivery, EnqueueCommand, ItemPayload, Lane, MessageContent, Mode, TurnMessage, TurnOverrides,
    TurnPayload, WorkItem,
};

use crate::{
    AddProfile, CreateSession, DataDir, MasterPorts, MasterRuntime, ModelCatalogs,
    ModelProviderFactory, RegisterProject, RuntimeConfig, RuntimeConfigParts, StoreBlobsFactory,
};

pub(crate) use environment::{FakeStore, environment_id, source_id};
pub(crate) use provider::{FakeFactory, Step, hanging_round, held_text_round, text_round};
pub(crate) use tool::{LingeringTool, ProcessTool, script_round, tool_round};
pub(crate) use workspace::{FakeExecutor, FakeTracker, FsSpoolsFactory};

mod environment;
pub(crate) mod folder;
mod provider;
mod tool;
mod workspace;

/// Every wait in these tests is bounded by this.
pub(crate) const WAIT: Duration = Duration::from_secs(20);

/// A temp dir holding a data directory and a git-looking repository.
pub(crate) struct Env {
    _root: TempDir,
    pub(crate) data: PathBuf,
    pub(crate) repo: PathBuf,
    pub(crate) factory: Arc<FakeFactory>,
    pub(crate) executor: Arc<FakeExecutor>,
    pub(crate) environments: Arc<FakeStore>,
    pub(crate) pool: BlockingPool,
    /// The tools offered to models; empty unless a test adds one.
    pub(crate) tools: Arc<StaticToolRegistry>,
    /// Model catalogue sources; none unless a test adds one.
    pub(crate) catalogs: ModelCatalogs,
    /// Replaces the SQLite session store when set.
    pub(crate) session_store: Option<Arc<dyn SessionStore>>,
}

impl Env {
    pub(crate) fn new(scripts: Vec<Vec<Step>>) -> Self {
        let root = TempDir::new().expect("temp dir");
        let data = root.path().join("data");
        let repo = root.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).expect("repo");
        Self {
            _root: root,
            data,
            repo,
            factory: Arc::new(FakeFactory::new(scripts)),
            executor: Arc::new(FakeExecutor::default()),
            environments: Arc::new(FakeStore::default()),
            pool: BlockingPool::new(BlockingPoolLimits::DEFAULT),
            tools: Arc::new(StaticToolRegistry::empty()),
            catalogs: ModelCatalogs::new(),
            session_store: None,
        }
    }

    /// Offers `tool` to models.
    pub(crate) fn with_tool(mut self, tool: Arc<dyn agent::Tool>) -> Self {
        self.tools = Arc::new(StaticToolRegistry::try_new(vec![tool]).expect("tools"));
        self
    }

    pub(crate) async fn start(&self) -> MasterRuntime {
        self.try_start(config(|_| {})).await.expect("start runtime")
    }

    pub(crate) async fn try_start(&self, config: RuntimeConfig) -> Result<MasterRuntime, Error> {
        self.try_start_with_limit(config, &crate::open_files::ProcessNofile)
            .await
    }

    /// Starts with the open-file limit read from `limit`.
    pub(crate) async fn try_start_with_limit(
        &self,
        config: RuntimeConfig,
        limit: &dyn crate::open_files::NofileLimit,
    ) -> Result<MasterRuntime, Error> {
        let dir = DataDir::open(&self.data)?;
        let keys = FileKeyStore::open(dir.keys_dir()).expect("key store");
        let store = timeout(
            WAIT,
            SqliteMasterStore::open(&dir.master_db_path(), OpenMode::Create),
        )
        .await
        .expect("open in time")
        .expect("master store");
        let pool = self.pool.clone();
        let blob_pool = self.pool.clone();
        let ports = MasterPorts {
            master_store: Arc::new(store),
            session_store: self
                .session_store
                .clone()
                .unwrap_or_else(|| Arc::new(SqliteSessionStore::new())),
            blobs: Arc::new(StoreBlobsFactory::new(
                move |dir: &Path| {
                    FileBlobStore::new(dir.to_path_buf(), blob_pool.clone(), FsLimits::DEFAULT)
                },
                pool.clone(),
                64 * 1024 * 1024,
            )),
            keys: Arc::new(keys),
            providers: Arc::clone(&self.factory) as Arc<dyn ModelProviderFactory>,
            catalogs: self.catalogs.clone(),
            tools: Arc::new(
                agent::ToolComposition::try_new(
                    Arc::clone(&self.tools) as Arc<dyn agent::ToolRegistry>,
                    Arc::new(tool::TestScript::new()),
                )
                .expect("composition"),
            ),
            tracker: Arc::new(FakeTracker),
            executor: Arc::clone(&self.executor) as Arc<dyn exec::CommandExecutor>,
            operations: crate::OperationIndex::default(),
            environments: Arc::clone(&self.environments) as Arc<dyn exec::EnvironmentStore>,
            spools: Arc::new(FsSpoolsFactory(pool.clone())),
            pool,
        };
        timeout(
            WAIT,
            MasterRuntime::start_with_limit(dir, ports, config, limit),
        )
        .await
        .expect("start in time")
    }

    pub(crate) fn keys(&self) -> FileKeyStore {
        FileKeyStore::open(self.data.join("keys")).expect("key store")
    }

    pub(crate) fn session_dir(&self, session_id: SessionId) -> PathBuf {
        self.data.join("sessions").join(session_id.to_string())
    }

    /// A read-only view of a session database.
    pub(crate) async fn reader(&self, session_id: SessionId) -> Box<dyn SessionDb> {
        let path = self.session_dir(session_id).join("session.db");
        timeout(
            WAIT,
            SessionStore::open(&SqliteSessionStore::new(), &path, SessionOpenMode::ReadOnly),
        )
        .await
        .expect("open in time")
        .expect("open reader")
    }

    pub(crate) async fn item(&self, session_id: SessionId, item: id_base::ItemId) -> WorkItem {
        self.reader(session_id)
            .await
            .work_item(item)
            .await
            .expect("read item")
            .expect("item exists")
    }
}

pub(crate) fn config(change: impl FnOnce(&mut RuntimeConfigParts)) -> RuntimeConfig {
    let turn = session_runtime::re_exports::TurnConfig::default();
    let actor = ActorConfig::try_new(ActorConfigParts {
        stop_drain_deadline: Duration::from_millis(300),
        store_op_deadline: Duration::from_secs(5),
        turn,
        ..ActorConfigParts::default()
    })
    .expect("actor config");
    let mut parts = RuntimeConfigParts::new(
        MasterDisplayName::try_from("test master").expect("name"),
        KeyStoreBackend::File,
    );
    parts.actor = actor;
    parts.restart_backoff = [
        Duration::from_millis(50),
        Duration::from_millis(100),
        Duration::from_millis(150),
    ];
    parts.idle_sweep = Duration::from_millis(50);
    parts.actor_shutdown_deadline = Duration::from_secs(5);
    parts.store_op_deadline = Duration::from_secs(5);
    change(&mut parts);
    RuntimeConfig::try_new(parts).expect("runtime config")
}

/// The acting party of fixture commands. Device actors must be paired first, because
/// catalog attribution references the device registry.
pub(crate) fn device() -> Actor {
    Actor::Master
}

pub(crate) fn key() -> IdempotencyKey {
    IdempotencyKey::random().expect("entropy")
}

pub(crate) async fn register(runtime: &MasterRuntime, env: &Env) -> Project {
    let command = RegisterProject {
        repo_path: env.repo.clone(),
        name: None,
    };
    timeout(WAIT, runtime.register_project(command, device(), key()))
        .await
        .expect("register in time")
        .expect("register")
        .value
}

pub(crate) fn profile_command(name: &str, secret: Option<&str>) -> AddProfile {
    AddProfile {
        name: ProfileName::try_from(name).expect("name"),
        provider: ProviderSettings::OpenAi,
        model: ModelName::try_from("fake-model").expect("model"),
        base_url: None,
        params: ProfileParams::default(),
        secret: secret
            .map(|secret| WriteOnlySecret::new(secret.as_bytes().to_vec()).expect("secret")),
    }
}

pub(crate) async fn add_profile(
    runtime: &MasterRuntime,
    name: &str,
    secret: Option<&str>,
) -> ModelProfile {
    timeout(
        WAIT,
        runtime.add_profile(profile_command(name, secret), device(), key()),
    )
    .await
    .expect("add in time")
    .expect("add profile")
    .value
}

pub(crate) fn create_command(project: &Project, profile: Option<ProfileId>) -> CreateSession {
    CreateSession {
        project_id: project.project_id,
        title: None,
        mode: Some(Mode::Ask),
        default_profile: profile,
    }
}

pub(crate) async fn create(
    runtime: &MasterRuntime,
    project: &Project,
    profile: Option<ProfileId>,
) -> SessionIndexEntry {
    timeout(
        WAIT,
        runtime.create_session(create_command(project, profile), device(), key()),
    )
    .await
    .expect("create in time")
    .expect("create session")
    .value
}

pub(crate) fn turn_request(body: &str) -> EnqueueRequest {
    let message = TurnMessage::new(MessageContent::inline(body).expect("inline"), Vec::new())
        .expect("message");
    let command = EnqueueCommand::new(
        Lane::Turn,
        ItemPayload::Turn(TurnPayload::Turn(message)),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .expect("turn command");
    EnqueueRequest {
        command,
        by: work_queue::Actor::Master,
        key: key(),
        uploads: Vec::new(),
    }
}

pub(crate) async fn enqueue(
    runtime: &MasterRuntime,
    session_id: SessionId,
    body: &str,
) -> id_base::ItemId {
    timeout(WAIT, runtime.enqueue(session_id, turn_request(body)))
        .await
        .expect("enqueue in time")
        .expect("enqueue")
        .item
        .id()
}

/// Polls `check` until it returns `Some`, failing after [`WAIT`].
pub(crate) async fn wait_for<T, F, Fut>(what: &str, mut check: F) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(value) = check().await {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        sleep(Duration::from_millis(20)).await;
    }
}

pub(crate) async fn shutdown(runtime: MasterRuntime) {
    timeout(WAIT, runtime.shutdown())
        .await
        .expect("shutdown in time")
        .expect("clean shutdown");
}
