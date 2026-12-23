//! A real master runtime with SQLite and file adapters, a scripted provider, and the
//! endpoint over a loopback WebSocket listener whose writes a test can hold back.

use std::{
    collections::VecDeque,
    future::Future,
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use agent::{
    BlockIndex, BlockKind, ChatRequest, FinishReason, LocalModel, ModelEvent, ModelProvider,
    ProviderCaps, ReasoningReplay, StaticToolRegistry, TokenUsage,
    re_exports::{BoxStream, CancellationToken},
};
use blobs_fs::{FileBlobStore, FsLimits};
use catalog::{BaseUrl, KeyStoreBackend, MasterDisplayName, ModelProfile, ProviderKind};
use hn_code_master_endpoint::{
    Accepted, BlobReader, DeviceConnections, Endpoint, EndpointConfig, EndpointConfigParts,
    RawListener, RawReader, RawWriter, RecvOutcome, StoreBlobReader, StoreUploads, UploadFault,
    WsListener,
    re_exports::{BoxFuture, RawMessage, ServerTransport},
};
use key_store::{FileKeyStore, ProviderSecret};
use master_runtime::{
    DataDir, MasterPorts, MasterRuntime, ModelCatalogs, ModelProviderFactory, RuntimeConfig,
    RuntimeConfigParts, StoreBlobsFactory,
};
use master_sqlite::{SqliteMasterStore, re_exports::OpenMode};
use runtime_base::{BlockingPool, BlockingPoolLimits};
use session_runtime::{ActorConfig, ActorConfigParts};
use session_sqlite::SqliteSessionStore;
use tempfile::TempDir;
use tokio::sync::{Semaphore, watch};

use crate::{
    environments::FakeEnvironments,
    models::FakeCatalog,
    stall::GatedSessions,
    workspace::{FakeExecutor, FakeTracker, FsSpoolsFactory, ProcessTool, TestScript},
};

/// Every wait in these tests is bounded by this.
pub(crate) const WAIT: Duration = Duration::from_secs(20);

/// Runs a test body with a hard deadline, so a hang fails instead of blocking.
pub(crate) async fn bounded<F: Future<Output = ()>>(body: F) {
    tokio::time::timeout(Duration::from_secs(90), body)
        .await
        .expect("the test finished in time");
}

pub(crate) fn deadline() -> Instant {
    Instant::now() + WAIT
}

/// One scripted provider step.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    Event(ModelEvent),
    /// Waits for one permit; the test releases it.
    Gate(Arc<Semaphore>),
    /// Never continues; a Stop cancels it.
    Hang,
}

pub(crate) fn start_block() -> Step {
    Step::Event(ModelEvent::BlockStart {
        index: BlockIndex::new(0),
        kind: BlockKind::Text,
    })
}

pub(crate) fn text(body: &str) -> Step {
    Step::Event(ModelEvent::TextDelta {
        index: BlockIndex::new(0),
        text: body.to_owned(),
    })
}

pub(crate) fn finish() -> Vec<Step> {
    vec![
        Step::Event(ModelEvent::Usage(TokenUsage {
            input: 10,
            output: 5,
            ..TokenUsage::default()
        })),
        Step::Event(ModelEvent::Finish {
            reason: FinishReason::EndTurn,
        }),
    ]
}

pub(crate) fn text_round(body: &str) -> Vec<Step> {
    let mut steps = vec![start_block(), text(body)];
    steps.extend(finish());
    steps
}

/// Plays one script per call; the last script repeats.
#[derive(Debug, Default)]
pub(crate) struct FakeProvider {
    scripts: Mutex<VecDeque<Vec<Step>>>,
    last: Mutex<Vec<Step>>,
    requests: Mutex<Vec<ChatRequest>>,
    local_models: Mutex<Option<Result<Vec<LocalModel>, agent::ErrorKind>>>,
}

impl FakeProvider {
    pub(crate) fn push(&self, script: Vec<Step>) {
        self.scripts.lock().unwrap().push_back(script);
    }

    pub(crate) fn set_local_models(&self, result: Result<Vec<LocalModel>, agent::ErrorKind>) {
        *self.local_models.lock().unwrap() = Some(result);
    }

    /// The user texts of every request so far, in order.
    pub(crate) fn user_texts(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .flat_map(|request| request.messages().to_vec())
            .filter_map(|message| match message {
                agent::ChatMessage::User { text } => Some(text),
                _ => None,
            })
            .collect()
    }
}

impl ModelProvider for FakeProvider {
    fn local_models(
        &self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<Option<Vec<LocalModel>>, agent::Error>> {
        let response = self.local_models.lock().unwrap().clone();
        Box::pin(async move {
            response.transpose().map_err(|kind| {
                agent::Error::new(kind, "provider response must stay out of the reply")
            })
        })
    }

    fn stream<'a>(
        &'a self,
        request: ChatRequest,
        _cancel: CancellationToken,
    ) -> BoxStream<'a, Result<ModelEvent, agent::Error>> {
        self.requests.lock().unwrap().push(request);
        let steps = match self.scripts.lock().unwrap().pop_front() {
            Some(steps) => {
                self.last.lock().unwrap().clone_from(&steps);
                steps
            }
            None => self.last.lock().unwrap().clone(),
        };
        Box::pin(futures_util::stream::unfold(
            steps.into_iter(),
            |mut steps| async move {
                loop {
                    match steps.next()? {
                        Step::Event(event) => return Some((Ok(event), steps)),
                        Step::Gate(gate) => gate.acquire().await.expect("gate open").forget(),
                        Step::Hang => std::future::pending::<()>().await,
                    }
                }
            },
        ))
    }

    fn capabilities(&self) -> ProviderCaps {
        ProviderCaps {
            tool_calls: true,
            thinking: true,
            reasoning_replay: ReasoningReplay::NotRequired,
            replay_format: None,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct FakeFactory {
    pub(crate) provider: Arc<FakeProvider>,
}

impl ModelProviderFactory for FakeFactory {
    fn probe_local_models<'a>(
        &'a self,
        base_url: &'a BaseUrl,
        api_key: Option<&'a str>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<Option<Vec<LocalModel>>, agent::Error>> {
        match (base_url.as_str(), api_key) {
            ("http://127.0.0.1:30000/v1", Some("draft-fixture-key")) => {
                self.provider.local_models(cancel)
            }
            ("http://127.0.0.1:30000/v1", _) => Box::pin(async {
                Err(agent::Error::new(
                    agent::ErrorKind::Authentication,
                    "test key rejected",
                ))
            }),
            _ => Box::pin(async { Ok(None) }),
        }
    }

    fn build(
        &self,
        _profile: &ModelProfile,
        _secret: Option<&ProviderSecret>,
    ) -> Result<Option<Arc<dyn ModelProvider>>, master_runtime::Error> {
        Ok(Some(Arc::clone(&self.provider) as Arc<dyn ModelProvider>))
    }
}

/// Holds back every connection's writes while closed.
#[derive(Clone, Debug)]
pub(crate) struct WriteGate(watch::Sender<bool>);

impl WriteGate {
    fn new() -> Self {
        Self(watch::Sender::new(true))
    }

    pub(crate) fn close(&self) {
        self.0.send_replace(false);
    }

    pub(crate) fn open(&self) {
        self.0.send_replace(true);
    }

    fn watch(&self) -> watch::Receiver<bool> {
        self.0.subscribe()
    }
}

/// Holds back every `ReadBlob` read while closed.
struct GatedBlobs {
    inner: Arc<dyn BlobReader>,
    gate: watch::Receiver<bool>,
}

impl BlobReader for GatedBlobs {
    fn read(
        &self,
        session: id_base::SessionId,
        digest: blobs::BlobDigest,
        offset: u64,
        len: usize,
    ) -> BoxFuture<'_, Result<Option<blobs::BlobRange>, hn_code_master_endpoint::Error>> {
        let mut gate = self.gate.clone();
        Box::pin(async move {
            let _open = gate.wait_for(|open| *open).await.is_ok();
            self.inner.read(session, digest, offset, len).await
        })
    }
}

struct TestListener {
    inner: WsListener,
    gate: WriteGate,
}

struct GatedWriter {
    inner: Box<dyn RawWriter>,
    gate: watch::Receiver<bool>,
}

impl RawWriter for GatedWriter {
    fn send_until(
        &mut self,
        message: RawMessage,
        deadline: Instant,
    ) -> BoxFuture<'_, Result<(), hn_code_master_endpoint::Error>> {
        Box::pin(async move {
            // A closed gate stalls this write; the deadline still applies after it opens.
            if self.gate.wait_for(|open| *open).await.is_err() {
                return Err(hn_code_master_endpoint::Error::new(
                    hn_code_master_endpoint::ErrorKind::Transport,
                    "gate dropped",
                ));
            }
            self.inner
                .send_until(
                    message,
                    deadline.max(Instant::now() + Duration::from_secs(5)),
                )
                .await
        })
    }

    fn close_until(
        &mut self,
        deadline: Instant,
    ) -> BoxFuture<'_, Result<(), hn_code_master_endpoint::Error>> {
        self.inner.close_until(deadline)
    }
}

struct Reader(Box<dyn RawReader>);

impl RawReader for Reader {
    fn recv_until(&mut self, deadline: Instant) -> BoxFuture<'_, RecvOutcome> {
        self.0.recv_until(deadline)
    }
}

impl RawListener for TestListener {
    fn accept(&self) -> BoxFuture<'_, Result<Accepted, hn_code_master_endpoint::Error>> {
        Box::pin(async move {
            let (reader, writer, _) = self.inner.accept().await?.into_parts();
            Ok(Accepted::new(
                Box::new(Reader(reader)),
                Box::new(GatedWriter {
                    inner: writer,
                    gate: self.gate.watch(),
                }),
                Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
            ))
        })
    }
}

/// The binary's classification of staging errors.
fn upload_fault(error: &blobs_fs::Error) -> Option<UploadFault> {
    use blobs_fs::ErrorKind as Kind;
    Some(match error.kind() {
        Kind::NotFound => UploadFault::NotFound,
        Kind::OffsetMismatch { received } => UploadFault::Offset { received },
        Kind::Incomplete => UploadFault::Incomplete,
        Kind::DigestMismatch | Kind::SizeMismatch => UploadFault::DigestMismatch,
        Kind::TooLarge => UploadFault::TooLarge,
        Kind::QuotaExceeded => UploadFault::QuotaExceeded,
        Kind::Busy => UploadFault::Busy,
        Kind::Conflict => UploadFault::Conflict,
        Kind::InvalidRequest => UploadFault::Invalid,
        _ => return None,
    })
}

/// A master with an endpoint on loopback.
pub(crate) struct Master {
    pub(crate) runtime: Arc<MasterRuntime>,
    pub(crate) store: Arc<SqliteMasterStore>,
    pub(crate) endpoint: Option<Endpoint>,
    pub(crate) url: String,
    pub(crate) factory: Arc<FakeFactory>,
    /// The OpenRouter catalogue source.
    pub(crate) catalog: Arc<FakeCatalog>,
    pub(crate) tool: Arc<ProcessTool>,
    pub(crate) environments: Arc<FakeEnvironments>,
    pub(crate) gate: WriteGate,
    /// Holds back blob reads while closed.
    pub(crate) blob_gate: WriteGate,
    /// Holds back every session commit while closed.
    pub(crate) session_gate: WriteGate,
    /// Keeps commands running after their output while closed.
    pub(crate) command_gate: WriteGate,
    pub(crate) data: PathBuf,
    pub(crate) repo: PathBuf,
    pub(crate) pool: BlockingPool,
    root: TempDir,
}

/// Fast test bounds; tests adjust them before start.
pub(crate) fn endpoint_parts() -> EndpointConfigParts {
    let mut parts = EndpointConfigParts::new("test master", Vec::new());
    parts.provider_kinds = vec![ProviderKind::OpenAi, ProviderKind::OpenRouter];
    parts.drain_deadline = Duration::from_millis(500);
    parts
}

fn runtime_config(change: impl FnOnce(&mut RuntimeConfigParts)) -> RuntimeConfig {
    let actor = ActorConfig::try_new(ActorConfigParts {
        stop_drain_deadline: Duration::from_millis(300),
        store_op_deadline: Duration::from_secs(5),
        ..ActorConfigParts::default()
    })
    .expect("actor config");
    let mut parts = RuntimeConfigParts::new(
        MasterDisplayName::try_from("test master").expect("name"),
        KeyStoreBackend::File,
    );
    parts.actor = actor;
    parts.actor_shutdown_deadline = Duration::from_secs(5);
    parts.store_op_deadline = Duration::from_secs(5);
    change(&mut parts);
    RuntimeConfig::try_new(parts).expect("runtime config")
}

impl Master {
    pub(crate) async fn start() -> Self {
        Self::start_with(|_| {}).await
    }

    pub(crate) async fn start_with(change: impl FnOnce(&mut EndpointConfigParts)) -> Self {
        Self::start_with_configs(|_| {}, change).await
    }

    pub(crate) async fn start_with_runtime(change: impl FnOnce(&mut RuntimeConfigParts)) -> Self {
        Self::start_with_configs(change, |_| {}).await
    }

    async fn start_with_configs(
        runtime_change: impl FnOnce(&mut RuntimeConfigParts),
        endpoint_change: impl FnOnce(&mut EndpointConfigParts),
    ) -> Self {
        let root = TempDir::new().expect("temp dir");
        let repo = root.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).expect("repo");
        std::fs::write(repo.join(".git").join("HEAD"), "ref: refs/heads/trunk\n").expect("head");
        Self::start_in(root, runtime_change, endpoint_change).await
    }

    /// Stops this master and starts a new one on the same data directory.
    pub(crate) async fn restart(self) -> Self {
        self.restart_with(|_| {}).await
    }

    /// [`Self::restart`] with other endpoint bounds.
    pub(crate) async fn restart_with(self, change: impl FnOnce(&mut EndpointConfigParts)) -> Self {
        let root = self.stop_keeping().await;
        Self::start_in(root, |_| {}, change).await
    }

    async fn start_in(
        root: TempDir,
        runtime_change: impl FnOnce(&mut RuntimeConfigParts),
        endpoint_change: impl FnOnce(&mut EndpointConfigParts),
    ) -> Self {
        let data = root.path().join("data");
        let repo = root.path().join("repo");
        let pool = BlockingPool::new(BlockingPoolLimits::DEFAULT);
        let dir = DataDir::open(&data).expect("data dir");
        let keys = FileKeyStore::open(dir.keys_dir()).expect("key store");
        let store = Arc::new(
            tokio::time::timeout(
                WAIT,
                SqliteMasterStore::open(&dir.master_db_path(), OpenMode::Create),
            )
            .await
            .expect("open in time")
            .expect("master store"),
        );
        let factory = Arc::new(FakeFactory::default());
        let catalog = Arc::new(FakeCatalog::default());
        let mut catalogs = ModelCatalogs::new();
        catalogs
            .register(
                ProviderKind::OpenRouter,
                Arc::clone(&catalog) as Arc<dyn agent::ModelCatalogSource>,
            )
            .expect("catalogue source");
        let command_gate = WriteGate::new();
        let executor = Arc::new(FakeExecutor {
            gate: command_gate.watch(),
        });
        let tool = Arc::new(ProcessTool::new());
        let environments = Arc::new(FakeEnvironments::default());
        let tools = StaticToolRegistry::try_new(vec![Arc::clone(&tool) as Arc<dyn agent::Tool>])
            .expect("tools");
        let blob_pool = pool.clone();
        let session_gate = WriteGate::new();
        let ports = MasterPorts {
            master_store: Arc::clone(&store) as Arc<dyn catalog::MasterStore>,
            session_store: Arc::new(GatedSessions {
                inner: Box::new(SqliteSessionStore::new()),
                gate: session_gate.watch(),
            }),
            blobs: Arc::new(StoreBlobsFactory::new(
                move |dir: &Path| {
                    FileBlobStore::new(dir.to_path_buf(), blob_pool.clone(), FsLimits::DEFAULT)
                },
                pool.clone(),
                64 * 1024 * 1024,
            )),
            keys: Arc::new(keys),
            providers: Arc::clone(&factory) as Arc<dyn ModelProviderFactory>,
            catalogs,
            tools: Arc::new(
                agent::ToolComposition::try_new(Arc::new(tools), Arc::new(TestScript::new()))
                    .expect("composition"),
            ),
            tracker: Arc::new(FakeTracker),
            executor: Arc::clone(&executor) as Arc<dyn exec::CommandExecutor>,
            environments: Arc::clone(&environments) as Arc<dyn exec::EnvironmentStore>,
            operations: master_runtime::OperationIndex::default(),
            spools: Arc::new(FsSpoolsFactory(pool.clone())),
            pool: pool.clone(),
        };
        let runtime = Arc::new(
            tokio::time::timeout(
                WAIT,
                MasterRuntime::start(dir, ports, runtime_config(runtime_change)),
            )
            .await
            .expect("start in time")
            .expect("start runtime"),
        );
        let transport = ServerTransport::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("ws://{}", transport.local_addr().expect("address"));
        let mut parts = endpoint_parts();
        parts.endpoints = vec![url.clone()];
        endpoint_change(&mut parts);
        let gate = WriteGate::new();
        let listener = TestListener {
            inner: WsListener::new(transport),
            gate: gate.clone(),
        };
        let reader_pool = pool.clone();
        let blob_gate = WriteGate::new();
        let blobs: Arc<dyn BlobReader> = Arc::new(GatedBlobs {
            inner: Arc::new(StoreBlobReader::new(&data, move |dir: &Path| {
                FileBlobStore::new(dir.to_path_buf(), reader_pool.clone(), FsLimits::DEFAULT)
            })),
            gate: blob_gate.watch(),
        });
        let stage_pool = pool.clone();
        let uploads = Arc::new(StoreUploads::new(
            &data,
            move |dir: &Path| {
                FileBlobStore::new(dir.to_path_buf(), stage_pool.clone(), FsLimits::DEFAULT)
                    .map(|store| store.upload_stage())
            },
            upload_fault,
        ));
        let endpoint = Endpoint::start(
            Arc::clone(&runtime),
            Box::new(listener),
            blobs,
            uploads,
            EndpointConfig::try_new(parts).expect("endpoint config"),
        )
        .expect("endpoint");
        Self {
            runtime,
            store,
            endpoint: Some(endpoint),
            url,
            factory,
            catalog,
            tool,
            environments,
            gate,
            blob_gate,
            session_gate,
            command_gate,
            data,
            repo,
            pool,
            root,
        }
    }

    /// The running endpoint's device connections.
    pub(crate) fn connections(&self) -> DeviceConnections {
        self.endpoint
            .as_ref()
            .expect("endpoint running")
            .connections()
    }

    pub(crate) fn key(&self) -> [u8; 32] {
        *self.runtime.identity().public_key().as_bytes()
    }

    /// Stops the endpoint, then the runtime; every task is joined.
    pub(crate) async fn stop(self) {
        drop(self.stop_keeping().await);
    }

    async fn stop_keeping(mut self) -> TempDir {
        if let Some(endpoint) = self.endpoint.take() {
            endpoint
                .shutdown(deadline())
                .await
                .expect("endpoint stopped");
        }
        let runtime = Arc::try_unwrap(self.runtime).expect("the endpoint released the runtime");
        tokio::time::timeout(WAIT, runtime.shutdown())
            .await
            .expect("shutdown in time")
            .expect("clean shutdown");
        drop(self.pool);
        self.root
    }
}
