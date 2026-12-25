//! A real SQLite session with a fake provider, fake master ports and an owned actor task.
use crate::prelude::*;

use std::{
    collections::{BTreeMap, VecDeque},
    num::NonZeroUsize,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use agent::{
    BlockIndex, BlockKind as ModelBlockKind, ChatMessage, ChatRequest, FinishReason, ModelEvent,
    ModelProvider, ProviderCaps, ReasoningReplay, ReplayFormat, TokenUsage,
    re_exports::{BoxFuture, BoxStream, CancellationToken},
};
use blobs_fs::{FileBlobStore, FsLimits};
use event_records::EventBody;
use id_base::ServerAddress;
use runtime_base::{BlockingPool, BlockingPoolLimits, TaskOwner};
use session::{
    ModelChoice, OpenMode, Session, SessionDb, SessionEvent, SessionKey, SessionSeed, SessionStore,
    re_exports::{
        Actor, BoundedText, DeviceId, EventHash, IdempotencyKey, ItemId, MasterId, Mode, ProfileId,
        ProjectId, QueueLimits, SessionId, Timestamp,
    },
};
use session_sqlite::SqliteSessionStore;
use tempfile::TempDir;
use tokio::{
    sync::{Notify, OnceCell, Semaphore, oneshot},
    time::{Instant, sleep, timeout},
};
use turn_engine::{ContextBudget, TurnConfig, TurnConfigParts};
use work_queue::{
    Delivery, EnqueueCommand, ItemPayload, ItemState, Lane, MessageContent, TurnMessage,
    TurnOverrides, TurnPayload, WorkItem,
};

use agent::{ProviderCallId, ToolComposition, ToolName};
use folder::{FileLimits, RepositoryPath};
use futures_util::future::{AbortHandle, Abortable};

use crate::{
    ActorConfig, ActorConfigParts, Asker, DeltaMode, EnqueueRequest, EventCursor, MasterResources,
    ModelPlace, ModelPurpose, ModelRequest, ModelResolver, ModelUnusable, NamedModel,
    ProjectWorkspace, ResolvedModel, ResourcePermit, SessionActor, SessionHandle, SessionPorts,
    StoreBlobs, SubscribeRequest, Subscription, SubscriptionItem, actor::Faults, ids::OsIds,
};

pub(crate) use environment::{FakeEnvironments, Kept};
pub(crate) use faults::{BlobGate, Fault, FaultyStore, Rule, Target};
use script::composition;
pub(crate) use workspace::{Act, Command, FakeExecutor, FakeTool, FakeTracker, FsSpools, Run};

mod environment;
mod faults;
mod script;
mod workspace;

/// A round that calls `name` once with `args`.
pub(crate) fn tool_round(id: &str, name: &str, args: &str) -> Vec<Step> {
    script_round(id, serde_json::json!([name, args]))
}

pub(crate) fn script_round(id: &str, code: serde_json::Value) -> Vec<Step> {
    let call_id = ProviderCallId::try_new(id).expect("call id");
    vec![
        Step::Event(ModelEvent::ToolCallStart {
            call_id: call_id.clone(),
            name: ToolName::try_new("run_script").expect("name"),
        }),
        Step::Event(ModelEvent::ToolArgsDelta {
            call_id: call_id.clone(),
            json: serde_json::json!({"code": code.to_string()}).to_string(),
        }),
        Step::Event(ModelEvent::ToolCallEnd { call_id }),
        Step::Event(ModelEvent::Finish {
            reason: FinishReason::ToolUse,
        }),
    ]
}

pub(crate) fn script_args(name: &str, args: &str) -> String {
    serde_json::json!({"code": serde_json::json!([name, args]).to_string()}).to_string()
}

/// Every wait in these tests is bounded by this.
pub(crate) const WAIT: Duration = Duration::from_secs(10);
/// The actor's and the engine's drain deadline in tests.
pub(crate) const DRAIN: Duration = Duration::from_millis(300);

/// One scripted step of a provider stream.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    Event(ModelEvent),
    /// The usage of a model that counts three bytes as a token.
    Usage,
    /// Fails with the provider's own text attached as a source.
    Fail(agent::ErrorKind, &'static str),
    /// Waits for the test.
    Until(Arc<Notify>),
    Hang,
}

pub(crate) fn start() -> Step {
    Step::Event(ModelEvent::BlockStart {
        index: BlockIndex::new(0),
        kind: ModelBlockKind::Text,
    })
}

pub(crate) fn delta(body: &str) -> Step {
    Step::Event(ModelEvent::TextDelta {
        index: BlockIndex::new(0),
        text: body.to_owned(),
    })
}

pub(crate) fn text_round(body: &str) -> Vec<Step> {
    vec![
        start(),
        delta(body),
        Step::Usage,
        Step::Event(ModelEvent::Finish {
            reason: FinishReason::EndTurn,
        }),
    ]
}

/// A text block that streams `parts` and then never ends.
pub(crate) fn hanging_round(parts: &[&str]) -> Vec<Step> {
    let mut steps = vec![start()];
    steps.extend(parts.iter().map(|part| delta(part)));
    steps.push(Step::Hang);
    steps
}

/// Everything the model reads in `request`, as text and JSON.
pub(crate) fn sent(request: &ChatRequest) -> String {
    let texts = request.messages().iter().flat_map(|message| match message {
        ChatMessage::User { text } => vec![text.clone()],
        ChatMessage::Assistant {
            blocks, tool_calls, ..
        } => {
            let blocks = blocks.iter().map(|block| block.text.clone());
            let calls = tool_calls
                .iter()
                .map(|call| call.arguments().as_str().to_owned());
            blocks.chain(calls).collect()
        }
        ChatMessage::ToolResult { content, .. } => vec![content.clone()],
    });
    texts.collect::<Vec<_>>().join("\n")
}

/// Plays one script per call; the last script repeats.
pub(crate) struct FakeProvider {
    scripts: Mutex<VecDeque<Vec<Step>>>,
    last: Mutex<Vec<Step>>,
    pub(crate) calls: AtomicUsize,
    /// Every request, in order.
    pub(crate) requests: Mutex<Vec<ChatRequest>>,
}

impl FakeProvider {
    pub(crate) fn new(scripts: Vec<Vec<Step>>) -> Self {
        Self {
            scripts: Mutex::new(scripts.into()),
            last: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
        }
    }

    /// Adds a round after the ones not played yet.
    pub(crate) fn push(&self, steps: Vec<Step>) {
        self.scripts.lock().expect("lock").push_back(steps);
    }

    /// Drops the rounds not played yet.
    pub(crate) fn clear(&self) {
        self.scripts.lock().expect("lock").clear();
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl ModelProvider for FakeProvider {
    fn stream<'a>(
        &'a self,
        request: ChatRequest,
        _cancel: CancellationToken,
    ) -> BoxStream<'a, Result<ModelEvent, agent::Error>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let input = request.input_bytes() as u64 / 3;
        self.requests.lock().expect("lock").push(request);
        let steps = match self.scripts.lock().expect("lock").pop_front() {
            Some(steps) => {
                self.last.lock().expect("lock").clone_from(&steps);
                steps
            }
            None => self.last.lock().expect("lock").clone(),
        };
        let written = steps.iter().map(|step| match step {
            Step::Event(ModelEvent::TextDelta { text, .. }) => text.len() as u64,
            _ => 0,
        });
        let usage = TokenUsage {
            input,
            output: written.sum::<u64>() / 3 + 1,
            ..TokenUsage::default()
        };
        Box::pin(futures_util::stream::unfold(
            steps.into_iter(),
            move |mut steps| async move {
                let mut step = steps.next()?;
                if let Step::Until(go) = step {
                    go.notified().await;
                    step = steps.next()?;
                }
                match step {
                    Step::Event(event) => Some((Ok(event), steps)),
                    Step::Usage => Some((Ok(ModelEvent::Usage(usage)), steps)),
                    Step::Fail(kind, text) => {
                        let detail = agent::ProviderDetail::sanitised(text)
                            .map(|detail| Box::new(detail) as error_base::BoxError);
                        let error = agent::Error::new_with_source(kind, "provider failed", detail);
                        Some((Err(error), steps))
                    }
                    Step::Until(_) | Step::Hang => std::future::pending().await,
                }
            },
        ))
    }

    fn capabilities(&self) -> ProviderCaps {
        ProviderCaps {
            tool_calls: true,
            thinking: true,
            reasoning_replay: ReasoningReplay::NotRequired,
            replay_format: Some(ReplayFormat::OpenRouterReasoningDetailsV1),
        }
    }
}

/// Semaphore-backed master resources.
pub(crate) struct FakeResources {
    pub(crate) session_active: Arc<Semaphore>,
    pub(crate) model: Arc<Semaphore>,
    /// The model slots of titles.
    pub(crate) title_model: Arc<Semaphore>,
    /// Every model request made, in order.
    pub(crate) model_requests: Mutex<Vec<ModelRequest>>,
    /// How often a place at the model was given up.
    pub(crate) given_up: Arc<AtomicUsize>,
    /// When requests were sent and answered, in order.
    pub(crate) marks: Arc<Mutex<Vec<&'static str>>>,
    /// How often `session-active` was asked for.
    pub(crate) active_requests: AtomicUsize,
}

/// A place that waits for the one semaphore of [`FakeResources`]; always one ahead.
struct FakePlace {
    model: Arc<Semaphore>,
    given_up: Arc<AtomicUsize>,
    marks: Arc<Mutex<Vec<&'static str>>>,
}

impl ModelPlace for FakePlace {
    fn acquire<'a>(
        &'a self,
        ahead: &'a (dyn Fn(u32) + Send + Sync),
    ) -> BoxFuture<'a, Result<ResourcePermit, Error>> {
        Box::pin(async move {
            if let Ok(permit) = Arc::clone(&self.model).try_acquire_owned() {
                return Ok(ResourcePermit::new(permit));
            }
            ahead(1);
            let permit = Arc::clone(&self.model)
                .acquire_owned()
                .await
                .map_err(|source| session_runtime_err!(Port, "semaphore closed", source))?;
            Ok(ResourcePermit::new(permit))
        })
    }

    fn give_up(&self) {
        self.given_up.fetch_add(1, Ordering::SeqCst);
    }

    fn request_sent(&self) {
        self.marks.lock().expect("lock").push("sent");
    }

    fn answer_began(&self) {
        self.marks.lock().expect("lock").push("answered");
    }
}

pub(crate) const SLOTS: usize = 4;

impl FakeResources {
    pub(crate) fn new() -> Self {
        Self {
            session_active: Arc::new(Semaphore::new(SLOTS)),
            model: Arc::new(Semaphore::new(SLOTS)),
            title_model: Arc::new(Semaphore::new(SLOTS)),
            model_requests: Mutex::default(),
            given_up: Arc::default(),
            marks: Arc::default(),
            active_requests: AtomicUsize::new(0),
        }
    }

    /// Returns `true` when every permit is back.
    pub(crate) fn all_released(&self) -> bool {
        [&self.session_active, &self.model, &self.title_model]
            .into_iter()
            .all(|slots| slots.available_permits() == SLOTS)
    }

    /// Waits for every permit after a crash, which aborts the tasks without joining them.
    pub(crate) async fn released(&self) {
        let deadline = Instant::now() + WAIT;
        while !self.all_released() {
            assert!(Instant::now() < deadline, "a permit is still held");
            sleep(Duration::from_millis(5)).await;
        }
    }
}

impl MasterResources for FakeResources {
    fn model_place(&self, request: ModelRequest) -> Box<dyn ModelPlace> {
        let model = match request.purpose {
            ModelPurpose::Title => &self.title_model,
            ModelPurpose::Turn | ModelPurpose::Summary => &self.model,
        };
        self.model_requests.lock().expect("lock").push(request);
        Box::new(FakePlace {
            model: Arc::clone(model),
            given_up: Arc::clone(&self.given_up),
            marks: Arc::clone(&self.marks),
        })
    }

    fn work_permit(&self, _asker: Asker) -> BoxFuture<'_, Result<ResourcePermit, Error>> {
        self.active_requests.fetch_add(1, Ordering::SeqCst);
        let semaphore = Arc::clone(&self.session_active);
        Box::pin(async move {
            let permit = semaphore
                .acquire_owned()
                .await
                .map_err(|source| session_runtime_err!(Port, "semaphore closed", source))?;
            Ok(ResourcePermit::new(permit))
        })
    }
}

/// Resolves every profile to the fake provider, or to nothing; titles go to their own.
pub(crate) struct FakeModels {
    provider: Arc<FakeProvider>,
    pub(crate) title: Arc<FakeProvider>,
    pub(crate) no_profile: AtomicBool,
    pub(crate) budget: ContextBudget,
    /// The model and budget every profile names from now on, instead of the first ones.
    pub(crate) switched: Mutex<Option<(&'static str, ContextBudget)>>,
    /// Profiles that do not name the first model.
    pub(crate) profiles: Mutex<BTreeMap<ProfileId, FakeProfile>>,
    /// How often a turn, a title or a measurement asked for a model.
    pub(crate) resolved: AtomicUsize,
    /// Lookups wait here while it is closed to them.
    pub(crate) gate: Semaphore,
}

/// What a profile of [`FakeModels::profiles`] leads to.
#[derive(Clone, Copy, Debug)]
pub(crate) enum FakeProfile {
    Model(&'static str, ContextBudget),
    Removed,
    KeyMissing,
}

impl FakeModels {
    pub(crate) fn set(&self, profile: ProfileId, to: FakeProfile) {
        self.profiles.lock().expect("lock").insert(profile, to);
    }

    fn profile(&self, profile: ProfileId) -> Option<FakeProfile> {
        self.profiles.lock().expect("lock").get(&profile).copied()
    }

    fn resolved(
        &self,
        provider: &Arc<FakeProvider>,
        profile: Option<ProfileId>,
    ) -> Option<ResolvedModel> {
        let none = self.no_profile.load(Ordering::SeqCst);
        let switched = *self.switched.lock().expect("lock");
        let (model, budget) = switched.unwrap_or(("fake-model", self.budget));
        profile.filter(|_| !none).and_then(|profile_id| {
            let (model, budget) = match self.profile(profile_id) {
                Some(FakeProfile::Model(model, budget)) => (model, budget),
                Some(FakeProfile::Removed | FakeProfile::KeyMissing) => return None,
                None => (model, budget),
            };
            let provider: Arc<dyn ModelProvider> = Arc::clone(provider) as _;
            Some(ResolvedModel {
                choice: ModelChoice {
                    profile_id,
                    provider_kind: BoundedText::new("fake").expect("fits"),
                    model: BoundedText::new(model).expect("fits"),
                },
                server: ServerAddress::of_url("http://localhost:1").expect("address"),
                first_event_max: Duration::from_secs(60),
                provider,
                budget,
                system: None,
            })
        })
    }
}

impl ModelResolver for FakeModels {
    fn resolve(
        &self,
        profile: Option<ProfileId>,
    ) -> BoxFuture<'_, Result<Option<ResolvedModel>, Error>> {
        self.resolved.fetch_add(1, Ordering::SeqCst);
        let resolved = self.resolved(&self.provider, profile);
        Box::pin(async move {
            let _open = self.gate.acquire().await.expect("gate");
            Ok(resolved)
        })
    }

    fn resolve_named<'a>(
        &'a self,
        model: &'a ModelChoice,
    ) -> BoxFuture<'a, Result<NamedModel, Error>> {
        let profile = self.profile(model.profile_id);
        let named = match profile {
            Some(FakeProfile::KeyMissing) => NamedModel::Unusable(ModelUnusable::SecretMissing),
            _ => NamedModel::of(model, self.resolved(&self.provider, Some(model.profile_id))),
        };
        Box::pin(async move { Ok(named) })
    }

    fn resolve_title(
        &self,
        session_default: Option<ProfileId>,
    ) -> BoxFuture<'_, Result<Option<ResolvedModel>, Error>> {
        let resolved = self.resolved(&self.title, session_default);
        Box::pin(async move { Ok(resolved) })
    }
}

pub(crate) fn key() -> SessionKey {
    SessionKey {
        session_id: SessionId::from_bytes([2; 16]),
        master_id: MasterId::from_bytes([1; 32]),
    }
}

pub(crate) fn device() -> Actor {
    Actor::Device(DeviceId::from_bytes([7; 32]))
}

pub(crate) fn idempotency_key() -> IdempotencyKey {
    IdempotencyKey::random().expect("entropy")
}

pub(crate) fn turn_command(body: &str) -> EnqueueCommand {
    let message = TurnMessage::new(MessageContent::inline(body).expect("inline"), Vec::new())
        .expect("message");
    EnqueueCommand::new(
        Lane::Turn,
        ItemPayload::Turn(TurnPayload::Turn(message)),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .expect("turn command")
}

pub(crate) fn config(change: impl FnOnce(&mut ActorConfigParts)) -> ActorConfig {
    let turn = TurnConfig::try_new(TurnConfigParts {
        stop_drain_deadline: DRAIN,
        ..TurnConfigParts::default()
    })
    .expect("turn config");
    let mut parts = ActorConfigParts {
        stop_drain_deadline: DRAIN,
        store_op_deadline: Duration::from_secs(5),
        turn,
        ..ActorConfigParts::default()
    };
    change(&mut parts);
    ActorConfig::try_new(parts).expect("actor config")
}

/// What an actor task ended with.
pub(crate) type Exit = oneshot::Receiver<Result<(), crate::ErrorKind>>;

/// A session database in a temp dir, its ports, and the tasks of its actors.
pub(crate) struct Harness {
    _dir: TempDir,
    pub(crate) path: PathBuf,
    /// The reader every item poll shares: opening one starts threads and checks the schema.
    polled: OnceCell<Box<dyn SessionDb>>,
    session_dir: PathBuf,
    pub(crate) provider: Arc<FakeProvider>,
    pub(crate) resources: Arc<FakeResources>,
    pub(crate) operations: crate::PhysicalOperations,
    pub(crate) models: Arc<FakeModels>,
    pub(crate) owner: TaskOwner,
    pub(crate) config: ActorConfig,
    pool: BlockingPool,
    pub(crate) tracker: Arc<FakeTracker>,
    pub(crate) executor: Arc<FakeExecutor>,
    pub(crate) tools: Arc<ToolComposition>,
    aborts: Vec<AbortHandle>,
    pub(crate) fs_limits: FsLimits,
    /// The store actors open through; SQLite with injectable faults.
    pub(crate) store: Arc<FaultyStore>,
    /// Replaces the blobs-fs spools when set.
    pub(crate) spools: Option<Arc<dyn crate::SessionSpools>>,
    /// Replaces each open's own blob port when set, so a test shares the actor's.
    pub(crate) blobs: Option<Arc<dyn crate::SessionBlobs>>,
    pub(crate) environment: Arc<FakeEnvironments>,
}

impl Harness {
    /// A titled session, so no title job runs.
    pub(crate) async fn new(scripts: Vec<Vec<Step>>, config: ActorConfig) -> Self {
        let title = work_queue::Title::new("test session").expect("title");
        Self::with_title(scripts, Vec::new(), config, Some(title)).await
    }

    /// An untitled session: the first completed turn enqueues a title job, which
    /// plays `title_scripts` on its own provider.
    pub(crate) async fn untitled(
        scripts: Vec<Vec<Step>>,
        title_scripts: Vec<Vec<Step>>,
        config: ActorConfig,
    ) -> Self {
        Self::with_title(scripts, title_scripts, config, None).await
    }

    async fn with_title(
        scripts: Vec<Vec<Step>>,
        title_scripts: Vec<Vec<Step>>,
        config: ActorConfig,
        title: Option<work_queue::Title>,
    ) -> Self {
        let dir = TempDir::new().expect("temp dir");
        let session_dir = dir.path().join("session");
        std::fs::create_dir_all(&session_dir).expect("session dir");
        let path = session_dir.join("session.db");
        let seed = SessionSeed {
            key: key(),
            project_id: ProjectId::from_bytes([3; 16]),
            mode: Mode::Agent,
            default_profile_id: Some(ProfileId::from_bytes([4; 16])),
            policy: None,
            title,
            created_by: device(),
            created_at: Timestamp::now().expect("clock"),
            limits: QueueLimits::default(),
        };
        let mut ids = OsIds;
        let (genesis, _) = Session::create(&seed, &mut ids)
            .expect("genesis")
            .into_parts();
        let store = SqliteSessionStore::new();
        let db = timeout(
            WAIT,
            SessionStore::create(&store, &path, seed.meta(), genesis),
        )
        .await
        .expect("create in time")
        .expect("create session");
        drop(db);
        let provider = Arc::new(FakeProvider::new(scripts));
        Self {
            _dir: dir,
            path,
            polled: OnceCell::new(),
            session_dir,
            models: Arc::new(FakeModels {
                provider: Arc::clone(&provider),
                title: Arc::new(FakeProvider::new(title_scripts)),
                no_profile: AtomicBool::new(false),
                budget: ContextBudget::default(),
                switched: Mutex::new(None),
                profiles: Mutex::new(BTreeMap::new()),
                resolved: AtomicUsize::new(0),
                gate: Semaphore::new(1),
            }),
            provider,
            resources: Arc::new(FakeResources::new()),
            operations: crate::PhysicalOperations::default(),
            owner: TaskOwner::new("test-actors", NonZeroUsize::new(4).expect("nonzero")),
            config,
            pool: BlockingPool::new(BlockingPoolLimits::DEFAULT),
            tracker: Arc::new(FakeTracker::default()),
            executor: Arc::new(FakeExecutor::default()),
            tools: composition(Vec::new()),
            aborts: Vec::new(),
            fs_limits: FsLimits::DEFAULT,
            store: Arc::new(FaultyStore::default()),
            spools: None,
            blobs: None,
            environment: Arc::new(FakeEnvironments::default()),
        }
    }

    /// Offers `tools` to the model in actors started from now on.
    pub(crate) fn with_tools(&mut self, tools: Vec<Arc<dyn agent::Tool>>) {
        self.tools = composition(tools);
    }

    /// The project folder.
    pub(crate) fn folder(&self) -> PathBuf {
        self.session_dir.parent().expect("dir").join("repo")
    }

    /// The session's scratch folder.
    pub(crate) fn scratch(&self) -> PathBuf {
        self.session_dir.join("scratch")
    }

    pub(crate) fn blob_store(&self) -> FileBlobStore {
        FileBlobStore::new(&self.session_dir, self.pool.clone(), self.fs_limits)
            .expect("blob store")
    }

    /// A new blob port over the session's blob store, as each actor open gets.
    pub(crate) fn blob_port(&self) -> Arc<dyn crate::SessionBlobs> {
        Arc::new(StoreBlobs::new(
            self.blob_store(),
            self.session_dir.join("tmp"),
            self.pool.clone(),
            64 * 1024 * 1024,
        ))
    }

    pub(crate) fn ports(&self) -> SessionPorts {
        std::fs::create_dir_all(self.folder()).expect("project folder");
        let project = ProjectWorkspace {
            folder: RepositoryPath::new(self.folder()).expect("folder"),
            file_limits: FileLimits::default(),
            tracking_dir: self.session_dir.join("changes"),
            scratch_dir: self.scratch(),
            data_dir: self.session_dir.clone(),
        };
        SessionPorts {
            operations: self.operations.clone(),
            store: Arc::clone(&self.store) as _,
            resources: Arc::clone(&self.resources) as _,
            models: Arc::clone(&self.models) as _,
            blobs: self.blobs.clone().unwrap_or_else(|| self.blob_port()),
            tools: Arc::clone(&self.tools),
            tracker: Arc::clone(&self.tracker) as _,
            executor: Arc::clone(&self.executor) as _,
            spools: self
                .spools
                .clone()
                .unwrap_or_else(|| Arc::new(FsSpools(self.blob_store()))),
            blocking: self.pool.clone(),
            project,
            environment: Arc::clone(&self.environment) as _,
        }
    }

    pub(crate) async fn try_open(&self) -> Result<(SessionActor, SessionHandle), Error> {
        self.try_open_as(key()).await
    }

    /// Opens the database expecting it to belong to `key`.
    pub(crate) async fn try_open_as(
        &self,
        key: SessionKey,
    ) -> Result<(SessionActor, SessionHandle), Error> {
        timeout(
            WAIT,
            SessionActor::open(
                &self.path,
                key,
                self.ports(),
                self.config,
                self.owner.token(),
            ),
        )
        .await
        .expect("open in time")
    }

    /// Opens an actor and runs it as an owned task.
    pub(crate) async fn start(&mut self) -> (SessionHandle, Exit) {
        self.start_with(Faults::default()).await
    }

    pub(crate) async fn start_with(&mut self, faults: Faults) -> (SessionHandle, Exit) {
        let (actor, handle) = self.try_open().await.expect("open actor");
        let actor = actor.with_faults(faults);
        let (exit_tx, exit) = oneshot::channel();
        let (abort, registration) = AbortHandle::new_pair();
        self.aborts.push(abort);
        self.owner
            .spawn("actor", move |_token| async move {
                let Ok(result) = Box::pin(Abortable::new(actor.run(), registration)).await else {
                    return Ok(());
                };
                let _gone = exit_tx.send(result.as_ref().map(drop).map_err(|e| e.kind().clone()));
                result
            })
            .expect("spawn actor");
        (handle, exit)
    }

    /// Drops every actor mid-step without its cancellation firing first, as a crash would.
    /// Joins the actors; their child tasks are aborted and end a moment later.
    pub(crate) async fn crash(&mut self) {
        for abort in self.aborts.drain(..) {
            abort.abort();
        }
        let _report = self.owner.shutdown(std::time::Instant::now()).await;
        self.owner = TaskOwner::new("test-actors", NonZeroUsize::new(4).expect("nonzero"));
        // The operation registry dies with the process.
        self.operations = crate::PhysicalOperations::default();
    }

    /// A read-only view of the database.
    pub(crate) async fn reader(&self) -> Box<dyn SessionDb> {
        timeout(
            WAIT,
            SessionStore::open(&SqliteSessionStore::new(), &self.path, OpenMode::ReadOnly),
        )
        .await
        .expect("open in time")
        .expect("open reader")
    }

    pub(crate) async fn item(&self, item: ItemId) -> WorkItem {
        self.polled
            .get_or_init(|| self.reader())
            .await
            .work_item(item)
            .await
            .expect("read item")
            .expect("item exists")
    }

    /// Polls the item until `done` holds.
    pub(crate) async fn wait_item(
        &self,
        item: ItemId,
        done: impl Fn(&ItemState) -> bool,
    ) -> WorkItem {
        let deadline = Instant::now() + WAIT;
        loop {
            let row = self.item(item).await;
            if done(row.state()) {
                return row;
            }
            assert!(Instant::now() < deadline, "item stayed {:?}", row.state());
            sleep(Duration::from_millis(20)).await;
        }
    }
}

/// Polls until `provider` has been called `calls` times; an executing item precedes the call.
pub(crate) async fn wait_calls(provider: &FakeProvider, calls: usize) {
    let deadline = Instant::now() + WAIT;
    while provider.calls() < calls {
        assert!(
            Instant::now() < deadline,
            "provider calls stayed below {calls}"
        );
        sleep(Duration::from_millis(5)).await;
    }
}

pub(crate) async fn enqueue(handle: &SessionHandle, body: &str) -> ItemId {
    enqueue_command(handle, turn_command(body)).await
}

pub(crate) async fn enqueue_command(handle: &SessionHandle, command: EnqueueCommand) -> ItemId {
    let request = EnqueueRequest {
        command,
        by: device(),
        key: idempotency_key(),
        uploads: Vec::new(),
    };
    timeout(WAIT, handle.enqueue(request))
        .await
        .expect("enqueue in time")
        .expect("enqueue")
        .item
        .id()
}

pub(crate) async fn subscribe(
    handle: &SessionHandle,
    after_seq: u64,
    after_hash: Option<EventHash>,
    deltas: DeltaMode,
) -> Subscription {
    let request = SubscribeRequest {
        from: EventCursor {
            after_seq,
            after_hash,
        },
        deltas,
    };
    timeout(WAIT, handle.subscribe(request))
        .await
        .expect("subscribe in time")
        .expect("subscribe")
}

pub(crate) async fn next(subscription: &mut Subscription) -> SubscriptionItem {
    timeout(WAIT, subscription.next())
        .await
        .expect("item in time")
        .expect("subscription read")
        .expect("subscription open")
}

pub(crate) fn decode(item: &SubscriptionItem) -> Vec<SessionEvent> {
    match item {
        SubscriptionItem::Events(records) => records
            .iter()
            .map(|record| {
                let body: EventBody = record.record().decode_body().expect("known kind");
                SessionEvent::try_from(body).expect("session event")
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Reads every event committed so far.
pub(crate) async fn events(handle: &SessionHandle) -> Vec<SessionEvent> {
    let mut subscription = subscribe(handle, 0, None, DeltaMode::Off).await;
    let mut events = Vec::new();
    loop {
        let item = next(&mut subscription).await;
        if matches!(item, SubscriptionItem::Live { .. }) {
            return events;
        }
        events.extend(decode(&item));
    }
}

/// Polls the events until `done` holds and returns them.
pub(crate) async fn wait_events(
    handle: &SessionHandle,
    done: impl Fn(&[SessionEvent]) -> bool,
) -> Vec<SessionEvent> {
    let deadline = Instant::now() + WAIT;
    loop {
        let events = events(handle).await;
        if done(&events) {
            return events;
        }
        assert!(Instant::now() < deadline, "events never matched");
        sleep(Duration::from_millis(20)).await;
    }
}

pub(crate) fn finished(events: &[SessionEvent]) -> Vec<&session::TurnFinished> {
    events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::TurnFinished(finished) => Some(&**finished),
            _ => None,
        })
        .collect()
}

/// Waits for the subscription's delta text to reach `expected`.
pub(crate) async fn wait_delta_text(subscription: &mut Subscription, expected: &str) {
    let mut text: BTreeMap<session::re_exports::BlockId, String> = BTreeMap::new();
    loop {
        match next(subscription).await {
            SubscriptionItem::BlockDelta {
                block_id, text: t, ..
            } => text.entry(block_id).or_default().push_str(&t),
            SubscriptionItem::BlockSnapshot(snapshot) => {
                text.insert(snapshot.block_id, snapshot.text);
            }
            _ => {}
        }
        if text.values().any(|text| text == expected) {
            return;
        }
    }
}

/// Waits for an actor task's exit.
pub(crate) async fn exit_of(exit: Exit) -> Result<(), crate::ErrorKind> {
    timeout(WAIT, exit)
        .await
        .expect("actor exits in time")
        .expect("exit reported")
}
