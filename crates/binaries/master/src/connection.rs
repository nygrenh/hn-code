#![allow(
    unused_imports,
    reason = "this module defines MasterEndpoint and take_process_supervisor_error, and gets Error/ErrorKind via a direct crate import"
)]
use crate::prelude::*;
use std::{
    collections::HashMap,
    fmt,
    future::Future,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use agent::ModelProvider;
use blobs_fs::FileBlobStore;
use codec_json::JsonCodec;
use exec::{Cancellation, CommandExecutor, CommandRequest, RelativeDirectory};
use exec_local::LocalExecutor;
use id_base::{ProjectId, RequestId, SessionId};
use key_store::KeyStore;
use master_services::MasterService;
use master_services::queue::QueueService;
use observe_base::tracing::{debug, error, info, warn};
use protocol::{
    Command, CommandEventResponse, Cursor, Frame, Message, PairingResponse, ResumeRequest,
    SyncResponse,
};
use replica::to_wire_event;
use secure_channel::{
    PeerIdentity, SecureChannel, ServerConfig, ServerHandshake, re_exports::NoiseKeyPair,
};
use session::{IdempotencyKey, SessionRepository, SessionStatus};
use time_base::Timestamp;
use transport_server::{ServerConnection, ServerConnectionWriter, ServerTransport};
use worktree::{BranchName, OperationControl, WorktreeManager, WorktreeRequest};
use worktree_git::GitWorktreeManager;

use crate::config::*;
use crate::queue_wire::*;
use crate::streaming::*;
use crate::wire::*;
use crate::{Error, ErrorKind};

type LegacyTurn = (
    id_base::Id,
    id_base::Id,
    std::pin::Pin<Box<dyn Future<Output = Result<Frame, Error>> + Send>>,
);

pub struct MasterEndpoint<R> {
    pub(crate) service: MasterService<R>,
    /// The default model provider, if one is configured. `None` when master
    /// started with no `TAU_MODEL_CONFIG`/`TAU_OPENAI_API_KEY` and no
    /// profile has been added yet via AddModelProfile/AddOpenRouterModelProfile.
    pub(crate) provider: Option<Arc<dyn ModelProvider>>,
    pub(crate) model_profiles: Arc<RwLock<ModelProfileRegistry>>,
    pub(crate) codec: JsonCodec,
    pub(crate) security: Arc<SecurityState>,
    pub(crate) config: MasterConfig,
    pub(crate) model_profile_configuration: Arc<::tokio::sync::Mutex<()>>,
    /// Serializes the legacy non-queue append path so concurrent retries
    /// cannot both observe a missing assistant response and invoke the model.
    pub(crate) legacy_message_generation: Arc<::tokio::sync::Mutex<()>>,
    pub(crate) execution: Option<Arc<ExecutionRuntime>>,
    pub(crate) approval_policy: Option<Arc<dyn agent::ApprovalPolicy>>,
    pub(crate) approvals: Arc<crate::approvals::ApprovalRegistry>,
    pub(crate) tools: HashMap<String, Arc<dyn agent::Tool>>,
    /// No-op worker plumbing for the durable command queue (unit U5, step 1
    /// of 5): not yet dispatched to by `handle_command` and not backed by a
    /// durable repository. See [`inert_queue_service`].
    pub(crate) queue: QueueService<Arc<DynQueueRepository>, R>,
    pub(crate) queue_enabled: bool,
    pub(crate) queue_notify: Arc<::tokio::sync::Notify>,
    pub(crate) queue_subscribers: Arc<QueueSubscriberRegistry>,
}
impl<R> Clone for MasterEndpoint<R> {
    fn clone(&self) -> Self {
        Self {
            service: self.service.clone(),
            provider: self.provider.clone(),
            model_profiles: Arc::clone(&self.model_profiles),
            codec: self.codec,
            security: Arc::clone(&self.security),
            config: self.config,
            model_profile_configuration: Arc::clone(&self.model_profile_configuration),
            legacy_message_generation: Arc::clone(&self.legacy_message_generation),
            execution: self.execution.clone(),
            approval_policy: self.approval_policy.clone(),
            approvals: Arc::clone(&self.approvals),
            tools: self.tools.clone(),
            queue: self.queue.clone(),
            queue_enabled: self.queue_enabled,
            queue_notify: Arc::clone(&self.queue_notify),
            queue_subscribers: Arc::clone(&self.queue_subscribers),
        }
    }
}
/// Owns blocking master tasks across startup, pairing, and endpoint shutdown.
///
/// Clone this handle when a cancellable startup wait and the eventual endpoint
/// need to share ownership. A caller that cancels startup must retain one clone
/// and call [`Self::drain`] before dropping the owner; started blocking work
/// cannot be force-aborted.
#[derive(Clone)]
pub struct MasterTaskOwner {
    pub(crate) blocking_tasks: Arc<BlockingTaskOwner>,
}

pub(crate) struct RegisteredTaskSupervisor {
    finished: Arc<AtomicBool>,
    _task: ::tokio::task::JoinHandle<()>,
}

pub(crate) static ORPHANED_TASK_SUPERVISORS: OnceLock<Mutex<Vec<RegisteredTaskSupervisor>>> =
    OnceLock::new();
pub(crate) static ORPHANED_TASK_ERRORS: OnceLock<Mutex<Vec<Error>>> = OnceLock::new();

pub(crate) fn reap_task_supervisors() {
    let Some(registry) = ORPHANED_TASK_SUPERVISORS.get() else {
        return;
    };
    match registry.lock() {
        Ok(mut tasks) => tasks.retain(|task| !task.finished.load(Ordering::Acquire)),
        Err(poisoned) => poisoned
            .into_inner()
            .retain(|task| !task.finished.load(Ordering::Acquire)),
    }
}

pub(crate) fn register_task_supervisor(
    task: ::tokio::task::JoinHandle<()>,
    finished: Arc<AtomicBool>,
) {
    reap_task_supervisors();
    let registry = ORPHANED_TASK_SUPERVISORS.get_or_init(|| Mutex::new(Vec::new()));
    match registry.lock() {
        Ok(mut tasks) => tasks.push(RegisteredTaskSupervisor {
            finished,
            _task: task,
        }),
        Err(poisoned) => poisoned.into_inner().push(RegisteredTaskSupervisor {
            finished,
            _task: task,
        }),
    }
    // A short-lived supervisor can finish before its handle reaches the
    // registry. Reap once more so that race cannot retain the final handle.
    reap_task_supervisors();
}

pub(crate) fn finish_task_supervisor(finished: &AtomicBool) {
    finished.store(true, Ordering::Release);
    reap_task_supervisors();
}

pub(crate) fn record_supervisor_error(error: Error) {
    let registry = ORPHANED_TASK_ERRORS.get_or_init(|| Mutex::new(Vec::new()));
    match registry.lock() {
        Ok(mut errors) => errors.push(error),
        Err(poisoned) => poisoned.into_inner().push(error),
    }
}

/// Takes the oldest failure reported by a process-level cleanup supervisor.
///
/// This is intended for callers that cancelled a serving or startup future and
/// need to inspect failures observed after ownership transferred to the
/// process-level supervisor. Errors are removed from the process-level queue
/// when returned; an empty queue returns `Ok(None)`.
///
/// # Errors
///
/// Returns [`ErrorKind::Lifecycle`] if the process-level error queue is
/// poisoned. The queued errors are retained in that case.
pub fn take_process_supervisor_error() -> Result<Option<Error>, Error> {
    reap_task_supervisors();
    let Some(registry) = ORPHANED_TASK_ERRORS.get() else {
        return Ok(None);
    };
    match registry.lock() {
        Ok(mut errors) => Ok(if errors.is_empty() {
            None
        } else {
            Some(errors.remove(0))
        }),
        Err(_poisoned) => Err(master_err!(
            Lifecycle,
            "process supervisor error queue is poisoned",
        )),
    }
}

impl fmt::Debug for MasterTaskOwner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MasterTaskOwner")
            .finish_non_exhaustive()
    }
}

impl MasterTaskOwner {
    /// Creates an empty owner for master blocking tasks.
    pub fn new() -> Self {
        Self {
            blocking_tasks: Arc::new(BlockingTaskOwner::new()),
        }
    }

    /// Joins owned blocking tasks within `timeout`.
    ///
    /// The timeout is a caller-visible drain deadline. If it expires, tasks
    /// remain owned by this handle and unstarted tasks are aborted; call this
    /// method again with a suitable deadline to complete the join. Started
    /// `spawn_blocking` work is allowed to finish and is never detached by this
    /// method.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Lifecycle`] when a task fails, the registry is
    /// poisoned, or the deadline expires. All tasks are still retained or
    /// joined after an error.
    ///
    /// # Cancellation
    ///
    /// If this future is cancelled, the owner retains every unjoined handle.
    /// A caller retaining this owner can call [`Self::drain`] again; when the
    /// last owner is dropped inside a Tokio runtime, the process-level
    /// supervisor drains the remaining handles in repeated finite slices.
    /// Failures observed by that supervisor are available through
    /// [`take_process_supervisor_error`].
    pub async fn drain(&self, timeout: Duration) -> Result<(), Error> {
        self.blocking_tasks.drain(timeout).await.map_or(Ok(()), Err)
    }

    fn blocking_tasks(&self) -> Arc<BlockingTaskOwner> {
        Arc::clone(&self.blocking_tasks)
    }
}

impl Default for MasterTaskOwner {
    fn default() -> Self {
        Self::new()
    }
}
/// Runs profile filesystem work on the blocking pool while retaining its join
/// handle in the endpoint's process-lifetime owner. Cancelling the caller only
/// cancels its wait; the owned operation is still drained or supervised.
pub(crate) async fn run_owned_profile_task<T>(
    task_owner: &MasterTaskOwner,
    operation: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error>
where
    T: Send + 'static,
{
    let (result_sender, result_receiver) = ::tokio::sync::oneshot::channel();
    let task = ::tokio::task::spawn_blocking(move || {
        let _send_result = result_sender.send(operation());
    });
    let task_id = task.id();
    task_owner.blocking_tasks().track(task)?;
    let result = result_receiver.await.map_err(|error| {
        master_err!(Lifecycle, "model profile configuration task failed", error)
    })?;
    // Receiving the result proves the operation itself completed, but not that
    // Tokio has marked the blocking task finished. Remove and join this exact
    // handle so successful calls cannot accumulate it. A cancelled waiter never
    // reaches this point, leaving the handle owned for endpoint drain.
    let task = task_owner.blocking_tasks().take_task(task_id)?;
    task.await.map_err(|error| {
        master_err!(Lifecycle, "model profile configuration task failed", error)
    })?;
    result
}

pub(crate) async fn clear_completed_profile_selection_intent(
    task_owner: &MasterTaskOwner,
    config_path: &Path,
    session_id: id_base::Id,
    request_id: id_base::Id,
    command_identity: id_base::CommandIdentity,
    profile: &str,
    status: SessionStatus,
) -> Result<bool, Error> {
    if status != SessionStatus::Completed {
        return Ok(false);
    }
    let config_path = config_path.to_owned();
    let profile = profile.to_owned();
    run_owned_profile_task(task_owner, move || {
        clear_model_profile_selection_intent(
            &config_path,
            session_id,
            request_id,
            command_identity,
            &profile,
        )
    })
    .await?;
    Ok(true)
}
impl Drop for MasterTaskOwner {
    fn drop(&mut self) {
        if Arc::strong_count(&self.blocking_tasks) != 1 || !self.blocking_tasks.has_tasks() {
            return;
        }
        let Ok(runtime) = ::tokio::runtime::Handle::try_current() else {
            return;
        };
        let blocking_tasks = Arc::clone(&self.blocking_tasks);
        let finished = Arc::new(AtomicBool::new(false));
        let supervisor_finished = Arc::clone(&finished);
        let supervisor = runtime.spawn(async move {
            if let Some(error) = supervise_blocking_tasks(blocking_tasks).await {
                record_supervisor_error(error);
            }
            finish_task_supervisor(&supervisor_finished);
        });
        register_task_supervisor(supervisor, finished);
    }
}

pub(crate) async fn supervise_blocking_tasks(tasks: Arc<BlockingTaskOwner>) -> Option<Error> {
    let mut first_error = None;
    while tasks.has_tasks() {
        if let Some(error) = tasks.drain(DEFAULT_SHUTDOWN_TIMEOUT).await
            && first_error.is_none()
        {
            first_error = Some(error);
        }
    }
    first_error
}
impl<R> fmt::Debug for MasterEndpoint<R> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MasterEndpoint")
            .field("service", &self.service)
            .field("provider", &"redacted")
            .field("codec", &"json")
            .field("security", &"redacted")
            .field("config", &self.config)
            .field("queue", &"shared")
            .finish()
    }
}
impl<R> MasterEndpoint<R> {
    /// Builds an endpoint with every always-default field filled in, leaving
    /// only `security` (and, through the public builders, `execution`) to
    /// vary between constructors.
    fn bare(
        service: MasterService<R>,
        provider: Option<Arc<dyn ModelProvider>>,
        security: SecurityState,
    ) -> Self {
        let queue = inert_queue_service(service.clone());
        let model_profiles = match provider.clone() {
            Some(provider) => ModelProfileRegistry::implicit(provider),
            None => ModelProfileRegistry::empty(),
        };
        Self {
            service,
            model_profiles: Arc::new(RwLock::new(model_profiles)),
            provider,
            codec: JsonCodec::default(),
            security: Arc::new(security),
            config: MasterConfig::default(),
            model_profile_configuration: Arc::new(::tokio::sync::Mutex::new(())),
            legacy_message_generation: Arc::new(::tokio::sync::Mutex::new(())),
            execution: None,
            approval_policy: None,
            approvals: Arc::new(crate::approvals::ApprovalRegistry::default()),
            tools: HashMap::new(),
            queue,
            queue_enabled: false,
            queue_notify: Arc::new(::tokio::sync::Notify::new()),
            queue_subscribers: Arc::new(QueueSubscriberRegistry::default()),
        }
    }

    #[cfg(test)]
    pub fn new(service: MasterService<R>, provider: Arc<dyn ModelProvider>) -> Result<Self, Error> {
        Ok(Self::bare(
            service,
            Some(provider),
            SecurityState::development()?,
        ))
    }

    /// Builds an endpoint with no default provider configured, mirroring a
    /// fresh master started with no `TAU_MODEL_CONFIG`/`TAU_OPENAI_API_KEY`.
    #[cfg(test)]
    pub fn without_provider(service: MasterService<R>) -> Result<Self, Error> {
        Ok(Self::bare(service, None, SecurityState::development()?))
    }

    #[cfg(test)]
    pub fn with_identity(
        service: MasterService<R>,
        provider: Arc<dyn ModelProvider>,
        identity: NoiseKeyPair,
    ) -> Self {
        Self::bare(
            service,
            Some(provider),
            SecurityState::with_identity(identity),
        )
    }

    /// Sets the approval policy consulted before running a model-requested
    /// tool call. Not yet wired to any external configuration surface.
    pub fn with_approval_policy(mut self, policy: Arc<dyn agent::ApprovalPolicy>) -> Self {
        self.approval_policy = Some(policy);
        self
    }

    /// Applies resource and deadline limits to this endpoint.
    pub fn with_config(mut self, config: MasterConfig) -> Self {
        self.config = config;
        self
    }

    /// Replaces the queue backing store, erasing `queue_repository` behind
    /// [`DynQueueRepository`] so the field type is unchanged. Used to swap
    /// the [`InertQueueRepository`] placeholder for a durable implementation
    /// after construction, typically the same repository already backing
    /// `service` (see [`MasterService::repository`]).
    pub fn with_queue_repository<Q>(mut self, queue_repository: Q) -> Self
    where
        Q: session::QueueRepository + Send + Sync + 'static,
        Q::Error: std::error::Error + Send + Sync + 'static,
    {
        let repository: Arc<DynQueueRepository> = Arc::new(ErasedQueueRepository(queue_repository));
        self.queue = QueueService::new(repository, self.service.clone());
        self.queue_enabled = true;
        self
    }

    pub(crate) fn with_model_profiles(
        mut self,
        profiles: ModelProfileRegistry,
    ) -> Result<Self, Error> {
        // No default profile is not fatal here: master may start unconfigured
        // and gain profiles later via AddModelProfile/AddOpenRouterModelProfile.
        self.provider = profiles.default_provider().ok();
        self.model_profiles = Arc::new(RwLock::new(profiles));
        Ok(self)
    }

    /// Returns the limits used by newly accepted connections.
    pub const fn config(&self) -> MasterConfig {
        self.config
    }

    /// Enables the bounded local execution adapter for one named workspace.
    ///
    /// # Errors
    /// Returns a startup error for relative roots, empty workspace names, or
    /// invalid execution limits. No process or filesystem mutation occurs.
    ///
    /// # Panics
    /// This method does not panic for arbitrary paths or limits.
    pub fn with_local_execution(
        mut self,
        workspace: impl Into<String>,
        repository: PathBuf,
        worktree_root: PathBuf,
        blob_root: PathBuf,
        max_concurrent: usize,
    ) -> Result<Self, Error> {
        let workspace = WorkspaceName::try_new(workspace.into())?;
        if !repository.is_absolute() || !worktree_root.is_absolute() || !blob_root.is_absolute() {
            return Err(master_err!(
                Startup,
                "local execution configuration is invalid"
            ));
        }
        let executor = LocalExecutor::new(max_concurrent).map_err(|error| {
            master_err!(Startup, "local executor configuration is invalid", error,)
        })?;
        let blobs = FileBlobStore::new(blob_root)
            .map_err(|error| master_err!(Startup, "blob store configuration is invalid", error,))?;
        let execution = Arc::new(ExecutionRuntime {
            executor,
            task_owner: self.security.task_owner.clone(),
            worktrees: GitWorktreeManager::default(),
            blobs,
            repository,
            worktree_root,
            workspace,
            active_execution_cancellations: Mutex::new(HashMap::new()),
            workspace_locks: Default::default(),
            apply_lock: Default::default(),
        });
        let run_command_tool = RunCommandTool {
            definition: run_command_tool_definition()?,
        };
        let mut tools: HashMap<String, Arc<dyn agent::Tool>> = HashMap::new();
        tools.insert("run_command".to_owned(), Arc::new(run_command_tool));
        self.execution = Some(execution);
        self.tools = tools;
        Ok(self)
    }

    /// Loads persistent identity and trusted peers synchronously.
    ///
    /// # Errors
    ///
    /// Returns key-store or validation errors. No endpoint is returned after a
    /// failed load.
    ///
    /// # Blocking
    ///
    /// This constructor performs filesystem I/O on the calling thread. Use
    /// [`Self::with_key_store_async`] from an async context.
    pub fn with_key_store(
        service: MasterService<R>,
        provider: Option<Arc<dyn ModelProvider>>,
        key_store: Arc<dyn KeyStore>,
        alias: impl Into<String>,
        pairing: Option<PairingCode>,
    ) -> Result<Self, Error> {
        let alias = alias.into();
        let identity = key_store
            .load_or_create_identity(&alias)
            .map_err(|error| key_store_error("failed to load master identity", error))?;
        let trusted_peers = key_store
            .load_trusted_peers(&alias)
            .map_err(|error| key_store_error("failed to load trusted devices", error))?;
        validate_trusted_peers(&trusted_peers)?;
        Ok(Self::from_persistent_security(
            service,
            provider,
            SecurityState::persistent(
                identity,
                key_store,
                alias,
                trusted_peers,
                pairing,
                MasterTaskOwner::new(),
            ),
        ))
    }

    /// Loads key material in an owned blocking task before the endpoint serves.
    /// `task_owner` must outlive this future and any cancellation cleanup.
    ///
    /// # Errors
    ///
    /// Returns a key-store, validation, or lifecycle error when loading fails
    /// or the blocking task cannot be joined. A failed startup retains its task
    /// in `task_owner` until the caller drains it.
    ///
    /// # Cancellation
    ///
    /// Cancellation is observed while waiting for the blocking task. It drops
    /// this future's wait, but does not detach the task: `task_owner` retains
    /// its handle and must be drained by the caller. Started filesystem work
    /// may finish before that join completes.
    ///
    /// # Blocking
    ///
    /// Key-store filesystem operations run on Tokio's blocking pool, not on an
    /// async executor worker.
    ///
    /// # Cleanup
    ///
    /// The tracked blocking task is joined by `task_owner` or its
    /// process-level supervisor. A started task is never detached when this
    /// future is cancelled.
    ///
    /// # Panics
    ///
    /// This constructor does not intentionally panic for key-store,
    /// cancellation, or task-join failures; they are returned as [`Error`].
    pub async fn with_key_store_async(
        service: MasterService<R>,
        provider: Option<Arc<dyn ModelProvider>>,
        key_store: Arc<dyn KeyStore>,
        alias: impl Into<String>,
        pairing: Option<PairingCode>,
        task_owner: &MasterTaskOwner,
    ) -> Result<Self, Error> {
        let alias = alias.into();
        let loading_store = Arc::clone(&key_store);
        let loading_alias = alias.clone();
        let (result_sender, result_receiver) = ::tokio::sync::oneshot::channel();
        let task = ::tokio::task::spawn_blocking(move || {
            let result = (|| {
                let identity = loading_store
                    .load_or_create_identity(&loading_alias)
                    .map_err(|error| key_store_error("failed to load master identity", error))?;
                let trusted_peers = loading_store
                    .load_trusted_peers(&loading_alias)
                    .map_err(|error| key_store_error("failed to load trusted devices", error))?;
                Ok::<_, Error>((identity, trusted_peers))
            })();
            let _send_result = result_sender.send(result);
        });
        task_owner.blocking_tasks().track(task).map_err(|error| {
            master_err!(Lifecycle, "master key-store task was not owned", error,)
        })?;
        let (identity, trusted_peers) = result_receiver
            .await
            .map_err(|error| master_err!(Lifecycle, "master key-store task failed", error,))??;
        validate_trusted_peers(&trusted_peers)?;

        Ok(Self::from_persistent_security(
            service,
            provider,
            SecurityState::persistent(
                identity,
                key_store,
                alias,
                trusted_peers,
                pairing,
                task_owner.clone(),
            ),
        ))
    }

    fn from_persistent_security(
        service: MasterService<R>,
        provider: Option<Arc<dyn ModelProvider>>,
        security: SecurityState,
    ) -> Self {
        Self::bare(service, provider, security)
    }
}
pub(crate) struct HandlerTaskOwner {
    pub(crate) handlers: ::tokio::task::JoinSet<Result<(), Error>>,
    execution: Option<Arc<ExecutionRuntime>>,
    armed: bool,
}

impl HandlerTaskOwner {
    pub(crate) fn new(execution: Option<Arc<ExecutionRuntime>>) -> Self {
        Self {
            handlers: ::tokio::task::JoinSet::new(),
            execution,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for HandlerTaskOwner {
    fn drop(&mut self) {
        if !self.armed || self.handlers.is_empty() {
            return;
        }
        // Do not abort a handler with local execution in flight: dropping its
        // executor future cannot confirm process-group termination or worktree
        // cleanup. Signal it and transfer it to a bounded supervisor instead.
        let Some(execution) = &self.execution else {
            self.handlers.abort_all();
            return;
        };
        let _cancel_result = execution.cancel_active_execution();
        let mut handlers = std::mem::replace(&mut self.handlers, ::tokio::task::JoinSet::new());
        let Ok(runtime) = ::tokio::runtime::Handle::try_current() else {
            handlers.abort_all();
            return;
        };
        let finished = Arc::new(AtomicBool::new(false));
        let supervisor_finished = Arc::clone(&finished);
        let supervisor = runtime.spawn(async move {
            let mut first_error = None;
            let drain = async {
                while let Some(result) = handlers.join_next().await {
                    match result {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) if is_expected_peer_fault(&error) => {}
                        Ok(Err(error)) => {
                            first_error.get_or_insert(error);
                        }
                        Err(error) if !error.is_cancelled() => {
                            first_error.get_or_insert_with(|| {
                                master_err!(
                                    Lifecycle,
                                    "master connection handler task failed",
                                    error,
                                )
                            });
                        }
                        Err(_) => {}
                    }
                }
            };
            if ::tokio::time::timeout(HANDLER_CLEANUP_SUPERVISOR_TIMEOUT, drain)
                .await
                .is_err()
            {
                handlers.abort_all();
                while handlers.join_next().await.is_some() {}
                first_error.get_or_insert_with(|| {
                    master_err!(Lifecycle, "master execution cleanup supervisor timed out")
                });
            }
            if let Some(error) = first_error {
                record_supervisor_error(error);
            }
            finish_task_supervisor(&supervisor_finished);
        });
        register_task_supervisor(supervisor, finished);
    }
}
/// How [`MasterEndpoint::handle_append_message`] should generate the model
/// turn: over an established client connection (able to push
/// [`Message::ChatResponseChunk`] frames as they arrive) or without one
/// (always falls back to non-streaming completion; used when a command
/// arrives without an in-flight connection, e.g. direct in-process calls).
pub(crate) enum AppendMessageMode<'a> {
    NonStreaming,
    Streaming(ConnectionContext<'a>),
    StreamingFrames(tokio::sync::mpsc::Sender<Frame>),
}

/// The write path for one connection: the writer half of the split
/// connection and the secure channel used to encrypt outgoing frames.
/// Bundled into one value so downstream call layers thread a single
/// parameter instead of the writer and channel separately.
pub(crate) struct ConnectionContext<'a> {
    pub(crate) writer: &'a mut ServerConnectionWriter,
    pub(crate) channel: &'a mut SecureChannel,
}

impl<'a> ConnectionContext<'a> {
    /// Reborrows this context with a shorter lifetime, so it can be passed
    /// into a call while leaving the original usable afterward.
    fn reborrow(&mut self) -> ConnectionContext<'_> {
        ConnectionContext {
            writer: &mut *self.writer,
            channel: &mut *self.channel,
        }
    }
}

impl<R> MasterEndpoint<R>
where
    R: SessionRepository + Send + Sync + 'static,
{
    /// Serves clients until the returned future is cancelled.
    ///
    /// Connection handlers are bounded and supervised. Dropping this future
    /// cancels the accept loop and its task registry; use
    /// [`Self::serve_with_shutdown`] when callers need graceful close and
    /// drain semantics.
    ///
    /// Per-connection requests are handled sequentially. Commands arriving on
    /// different connections are ordered by the repository's acquisition
    /// order. Expected peer faults are contained to their connection. Internal
    /// handler failures are returned after the configured drain deadline.
    /// Once decrypted plaintext reaches the JSON boundary, an oversized text
    /// resource is rejected before frame materialization, answered with an
    /// uncorrelated [`WireErrorCode::ResourceLimit`], and then the connection
    /// is closed; it cannot partially commit a domain command.
    ///
    /// # Cancellation
    ///
    /// Cancellation stops accepting and cancels owned handlers at their
    /// transport or request cancellation points. A request may be partially
    /// committed before cancellation; retry it with its idempotent request ID.
    /// The endpoint's blocking-task owner remains responsible for cleanup.
    ///
    /// # Blocking
    ///
    /// Key-store operations run on Tokio's blocking pool. Handler service and
    /// transport work is asynchronous and bounded by the configured deadlines.
    ///
    /// # Cleanup
    ///
    /// Cancellation transfers handler and blocking-task cleanup to the
    /// process-level supervisor, which retains started blocking work and
    /// drains it in finite slices. Use [`Self::serve_with_shutdown`] when a
    /// caller-controlled shutdown signal and graceful drain are available.
    /// Failures observed after cancellation are available through
    /// [`take_process_supervisor_error`].
    ///
    /// # Errors
    ///
    /// Returns a transport, handler, join, or cleanup error from the serving
    /// loop. A clean peer close is handled by its supervised connection and
    /// does not by itself fail this method.
    ///
    /// # Panics
    ///
    /// This method does not intentionally panic for transport or service
    /// failures; those are returned as [`Error`].
    pub async fn serve(self, server: ServerTransport) -> Result<(), Error> {
        self.serve_with_shutdown(server, std::future::pending::<()>())
            .await
    }

    /// Serves clients until `shutdown` resolves, then closes and joins active
    /// handlers using the configured shutdown deadline.
    ///
    /// Cancellation of `shutdown` is observed between transport operations and
    /// while a request is being handled. A request may therefore be dropped
    /// before its service operation commits; callers must use the service's
    /// idempotent request identity when retrying an uncertain command.
    /// The shutdown timeout bounds the graceful handler and blocking-task
    /// drain. Started blocking work is retained by the process-level
    /// supervisor if it cannot be joined before that deadline; it is never
    /// detached or silently discarded.
    ///
    /// Commands on one connection are ordered by receive order. The user event
    /// commits before provider invocation. Provider failure or cancellation
    /// leaves that user event durable without an assistant event. If provider
    /// success races with assistant persistence failure or cancellation, the
    /// external provider effect is uncertain and a retry may invoke it again;
    /// once the assistant event commits, retries return it without provider
    /// recall. Once decrypted
    /// plaintext reaches the JSON boundary, an oversized text resource is
    /// rejected before frame materialization, answered with an uncorrelated
    /// [`WireErrorCode::ResourceLimit`], and then the connection is closed
    /// without changing domain state.
    ///
    /// # Errors
    ///
    /// Returns accept, handler, join, or drain errors. A clean peer close and
    /// a clean shutdown are successful outcomes.
    ///
    /// # Cancellation
    ///
    /// Cancellation stops the accept loop and aborts cancellable handlers.
    /// Started blocking tasks remain owned by the process-level supervisor.
    /// A request may have committed before cancellation; retry it with its
    /// idempotent request identity.
    ///
    /// # Blocking
    ///
    /// Key-store work uses Tokio's blocking pool. Handler and transport work
    /// remain asynchronous and use the configured I/O deadlines.
    ///
    /// # Cleanup
    ///
    /// Shutdown drains every owned handler and blocking task within the
    /// configured deadline. If it expires, unstarted blocking tasks are
    /// aborted and started operations remain owned by the process-level
    /// supervisor for finite follow-up drain slices. If the serving future
    /// itself is cancelled, its handlers and blocking tasks are transferred to
    /// that supervisor after aborting cancellable handlers.
    ///
    /// # Panics
    ///
    /// This method does not intentionally panic for transport, service, or
    /// shutdown failures; those are returned as [`Error`].
    pub async fn serve_with_shutdown<F>(
        self,
        server: ServerTransport,
        shutdown: F,
    ) -> Result<(), Error>
    where
        F: Future<Output = ()> + Send,
    {
        let config = self.config;
        let permits = Arc::new(::tokio::sync::Semaphore::new(config.max_connections));
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::watch::channel(false);
        let worker_shutdown = shutdown_receiver.clone();
        let worker_endpoint = self.clone();
        let mut queue_worker =
            ::tokio::spawn(async move { worker_endpoint.run_queue_worker(worker_shutdown).await });
        let mut handler_owner = HandlerTaskOwner::new(self.execution.clone());
        let mut shutdown = std::pin::pin!(shutdown);
        let mut first_error = None;
        let mut accepting = true;
        // Captured once the queue worker's `JoinHandle` resolves inside the
        // select loop, so the post-loop drain reuses it instead of polling an
        // already-completed handle again.
        let mut queue_worker_outcome: Option<Result<(), Error>> = None;

        while accepting {
            ::tokio::select! {
                biased;
                _ = &mut shutdown => {
                    info!("master shutdown requested; draining connections");
                    accepting = false;
                }
                joined = handler_owner.handlers.join_next(), if !handler_owner.handlers.is_empty() => {
                    if let Some(result) = joined
                        && let Err(error) = supervised_handler_result(result)
                    {
                        first_error = Some(error);
                        accepting = false;
                    }
                }
                // The queue worker never returns while healthy and the queue is
                // enabled, so any exit here means it panicked, hit a fatal
                // error (lost lease, unresolved claim), or the queue is
                // disabled and it exited immediately at startup. Only the
                // failure cases are fatal to accepting new connections.
                result = &mut queue_worker, if queue_worker_outcome.is_none() => {
                    let outcome = match result {
                        Ok(Ok(())) => Ok(()),
                        Ok(Err(error)) => Err(error),
                        Err(join_error) => Err(master_err!(
                            Lifecycle,
                            "queue worker task panicked",
                            join_error,
                        )),
                    };
                    if let Err(error) = &outcome {
                        error!(error = %error.message(), "master queue worker failed; stopping the master");
                        accepting = false;
                    }
                    queue_worker_outcome = Some(outcome);
                }
                accepted = server.accept_until(operation_deadline(config.io_timeout)),
                    if permits.available_permits() > 0 => {
                    let connection = match accepted {
                        Ok(connection) => connection,
                        Err(error) if error.kind() == transport_server::ErrorKind::Timeout => {
                            continue;
                        }
                        // A per-attempt accept or handshake fault (a bad or
                        // abandoned connection) leaves the listener usable;
                        // only unexpected transport errors are fatal here.
                        Err(error) if error.kind() == transport_server::ErrorKind::Accept => {
                            warn!(error = %error.message(), "master rejected a client connection attempt");
                            continue;
                        }
                        Err(error) => {
                            error!(error = %error.message(), "master failed to accept a client");
                            first_error = Some(master_err!(
                                Transport,
                                "master failed to accept a client",
                                error,
                            ));
                            accepting = false;
                            continue;
                        }
                    };
                    let permit = match permits.clone().try_acquire_owned() {
                        Ok(permit) => permit,
                        Err(_error) => {
                            first_error = Some(master_err!(
                                Lifecycle,
                                "master connection capacity changed during accept"
                            ));
                            accepting = false;
                            continue;
                        }
                    };
                    debug!(
                        available_permits = permits.available_permits(),
                        "master accepted a connection"
                    );
                    let endpoint = self.clone();
                    let handler_shutdown = shutdown_receiver.clone();
                    handler_owner.handlers.spawn(async move {
                        let _permit = permit;
                        endpoint
                            .serve_connection(connection, handler_shutdown)
                            .await
                    });
                }
            }
        }

        let _send_result = shutdown_sender.send(true);
        server.shutdown();
        let (handler_drain, blocking_error, worker_result) = ::tokio::join!(
            drain_handlers(&mut handler_owner.handlers, config.shutdown_timeout),
            self.security.drain_blocking_tasks(config.shutdown_timeout),
            async {
                if let Some(outcome) = queue_worker_outcome {
                    return outcome;
                }
                match ::tokio::time::timeout(config.shutdown_timeout, queue_worker).await {
                    Ok(Ok(result)) => result,
                    Ok(Err(error)) => {
                        Err(master_err!(Lifecycle, "queue worker task failed", error))
                    }
                    Err(error) => Err(master_err!(
                        Lifecycle,
                        "queue worker drain timed out",
                        error
                    )),
                }
            },
        );
        let HandlerDrain {
            error: drain_error,
            timed_out: handler_drain_timed_out,
        } = handler_drain;
        let result = first_error
            .or(drain_error)
            .or(blocking_error)
            .or(worker_result.err())
            .map_or(Ok(()), Err);
        match &result {
            Ok(()) => info!("master drained all connections"),
            Err(error) => error!(error = %error.message(), "master drain finished with an error"),
        }
        // A timed-out local-execution handler remains armed so Drop transfers
        // it to the bounded cleanup supervisor instead of aborting worktree
        // cleanup mid-flight. Fully drained handlers can be discarded here.
        if !handler_drain_timed_out {
            handler_owner.disarm();
        }
        result
    }

    /// Accepts and serves one client with the configured lifecycle limits.
    ///
    /// The accept and handshake operations are bounded by `io_timeout`.
    /// Dropping this future closes the owned connection. If a trust or other
    /// blocking operation was started, its join remains owned by the
    /// process-level supervisor.
    ///
    /// # Errors
    ///
    /// Returns an accept, handshake, protocol, transport, or service error.
    /// A peer fault applies only to this connection.
    ///
    /// # Cancellation
    ///
    /// Cancellation closes the accepted connection at its next transport
    /// cancellation point. A command may have committed before cancellation;
    /// retry with its request ID to resolve an uncertain result.
    ///
    /// # Cleanup
    ///
    /// The connection and the endpoint's owned blocking tasks are joined or
    /// drained until the configured deadline. A started blocking task that
    /// outlives the deadline remains owned by the process-level supervisor,
    /// which continues finite follow-up drain slices rather than detaching it.
    ///
    /// # Blocking
    ///
    /// Key-store work uses Tokio's blocking pool. Transport and service work
    /// remain asynchronous and use the configured I/O deadline.
    ///
    /// # Panics
    ///
    /// This method does not intentionally panic for transport, service, or
    /// cleanup failures; those are returned as [`Error`] or retained by the
    /// process-level supervisor after cancellation.
    pub async fn serve_once(self, server: ServerTransport) -> Result<(), Error> {
        let connection = server
            .accept_until(operation_deadline(self.config.io_timeout()))
            .await
            .map_err(|error| master_err!(Transport, "master failed to accept a client", error,))?;
        server.shutdown();
        let (_shutdown_sender, shutdown_receiver) = ::tokio::sync::watch::channel(false);
        let result = self.serve_connection(connection, shutdown_receiver).await;
        match (
            result,
            self.security
                .drain_blocking_tasks(self.config.shutdown_timeout)
                .await,
        ) {
            (Err(error), _) => Err(error),
            (Ok(()), Some(error)) => Err(error),
            (Ok(()), None) => Ok(()),
        }
    }

    async fn serve_connection(
        &self,
        mut connection: ServerConnection,
        mut shutdown: ::tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), Error> {
        let config = self.security.server_config.clone();
        let mut handshake = ServerHandshake::new(config).map_err(|error| {
            master_err!(SecureChannel, "failed to initialize secure channel", error,)
        })?;
        let first = ::tokio::select! {
            result = connection.recv_until(operation_deadline(self.config.io_timeout())) => result
                .map_err(|error| master_err!(Transport, "master failed to receive handshake", error,))?
                .ok_or_else(|| master_err!(SecureChannel, "client closed during handshake"))?,
            _ = shutdown.changed() => return Ok(()),
        };
        let response = handshake
            .receive(&first)
            .map_err(
                |error| master_err!(SecureChannel, "master rejected client handshake", error,),
            )?
            .ok_or_else(|| master_err!(SecureChannel, "client sent an incomplete handshake"))?;
        ::tokio::select! {
            result = connection.send_until(
                response.into(),
                operation_deadline(self.config.io_timeout()),
            ) => result
                .map_err(|error| master_err!(Transport, "master failed to send handshake", error,))?,
            _ = shutdown.changed() => return Ok(()),
        }
        let final_frame = ::tokio::select! {
            result = connection.recv_until(operation_deadline(self.config.io_timeout())) => result
                .map_err(|error| {
                    master_err!(Transport, "master failed to receive final handshake", error,)
                })?
                .ok_or_else(|| master_err!(SecureChannel, "client closed during handshake"))?,
            _ = shutdown.changed() => return Ok(()),
        };
        if handshake
            .receive(&final_frame)
            .map_err(|error| master_err!(SecureChannel, "master rejected final handshake", error,))?
            .is_some()
        {
            return Err(master_err!(
                SecureChannel,
                "server handshake did not finish"
            ));
        }
        let mut channel = handshake.finish().map_err(|error| {
            master_err!(
                SecureChannel,
                "master could not establish secure channel",
                error,
            )
        })?;
        debug!(
            peer = %peer_fingerprint(channel.peer_identity()),
            "master established a secure channel"
        );
        let mut queue_subscription = if self.security.is_trusted(channel.peer_identity())? {
            Some(self.subscribe_queue_changes(channel.peer_identity())?)
        } else {
            None
        };

        let mut approval_subscription = if self.security.is_trusted(channel.peer_identity())? {
            Some(self.approvals.subscribe()?)
        } else {
            None
        };

        // Split so a queue-change broadcast can be pushed without blocking on
        // a pending read: `recv_until` is now cancellation-safe (dropping it
        // when a sibling select! branch wins loses no state), so it can be
        // constructed fresh each iteration instead of pinned and reused.
        let (mut reader, mut writer) = connection.into_split();

        let (legacy_sender, mut legacy_chunks) = tokio::sync::mpsc::channel::<Frame>(16);
        let mut legacy_turn: Option<LegacyTurn> = None;
        let mut closing_for_shutdown = false;
        let mut connection_fault = None;
        'serving: loop {
            let deadline = operation_deadline(if legacy_turn.is_some() {
                Duration::from_millis(protocol::TOOL_APPROVAL_TIMEOUT_MS)
            } else {
                self.config.io_timeout()
            });
            let bytes = loop {
                let notification = async {
                    match queue_subscription.as_mut() {
                        Some(subscription) => subscription.recv().await,
                        None => std::future::pending().await,
                    }
                };
                let approval_notification = async {
                    match approval_subscription.as_mut() {
                        Some(subscription) => subscription.recv().await,
                        None => std::future::pending().await,
                    }
                };
                let has_legacy_turn = legacy_turn.is_some();
                let completion = async {
                    match legacy_turn.as_mut() {
                        Some((request_id, _session_id, future)) => {
                            Some((*request_id, future.await))
                        }
                        None => std::future::pending().await,
                    }
                };
                ::tokio::select! {
                    completed = completion => {
                        if let Some((request_id,result))=completed {
                            legacy_turn=None;
                            // Flush buffered chunks before the correlated terminal response.
                            while let Ok(frame)=legacy_chunks.try_recv() {self.send_frame_to(&mut ConnectionContext {writer:&mut writer,channel:&mut channel},frame.message).await?;}
                            let response=match result {Ok(frame)=>frame,Err(error)=>Frame::new(Message::Error{request_id:Some(request_id),error:wire_error(&error)})};
                            self.send_frame_to(&mut ConnectionContext {writer:&mut writer,channel:&mut channel},response.message).await?;
                        }
                    },
                    chunk = legacy_chunks.recv(), if has_legacy_turn => {if let Some(frame)=chunk && let Err(error)=self.send_frame_to(&mut ConnectionContext {writer:&mut writer,channel:&mut channel},frame.message).await {connection_fault=Some(error);break 'serving;}},
                    approval = approval_notification => match approval {Some(frame)=>{if let Err(error)=self.send_frame_to(&mut ConnectionContext {writer:&mut writer,channel:&mut channel},frame.message).await {connection_fault=Some(error);break 'serving;}},None=>break 'serving},
                    result = reader.recv_until(deadline) => match result {Ok(bytes)=>break bytes,Err(error)=>{connection_fault=Some(master_err!(Transport,"master failed to receive a frame",error));break 'serving;}},
                    notification = notification => match notification {
                        Some(message) => {
                            self.send_frame_to(
                                &mut ConnectionContext {
                                    writer: &mut writer,
                                    channel: &mut channel,
                                },
                                message,
                            )
                            .await?;
                        }
                        // The registry only drops a sender after a failed
                        // bounded send. Closing this one peer leaves every
                        // other collaborator and the worker unaffected.
                        None => break 'serving,
                    },
                    _ = shutdown.changed() => {closing_for_shutdown=true;break 'serving;},
                }
            };
            let Some(bytes) = bytes else {
                break;
            };
            let plaintext = channel.decrypt(&bytes).map_err(|error| {
                master_err!(
                    SecureChannel,
                    "master received invalid encrypted frame",
                    error,
                )
            })?;
            let (response, mut close_after_response, request_id) = match decode_incoming_frame(
                &self.codec,
                &plaintext,
            ) {
                Ok(IncomingFrame::Request(frame)) => {
                    let frame = *frame;
                    let request_id = request_id_for_frame(&frame);
                    if !self.queue_enabled
                        && let Message::Command(Command::AppendMessage {
                            request_id,
                            session_id,
                            content,
                        }) = &frame.message
                    {
                        self.security.require_trusted(channel.peer_identity())?;
                        if legacy_turn.is_some() {
                            self.send_frame_to(
                                &mut ConnectionContext {
                                    writer: &mut writer,
                                    channel: &mut channel,
                                },
                                Message::Error {
                                    request_id: Some(*request_id),
                                    error: protocol::WireError::new(
                                        protocol::WireErrorCode::Conflict,
                                        "a chat turn is already active",
                                    ),
                                },
                            )
                            .await?;
                        } else {
                            let endpoint = self.clone();
                            let sender = legacy_sender.clone();
                            let request_id = *request_id;
                            let session_id = *session_id;
                            let content = content.clone();
                            legacy_turn = Some((
                                request_id,
                                session_id,
                                Box::pin(async move {
                                    let _guard = endpoint.legacy_message_generation.lock().await;
                                    Box::pin(endpoint.handle_append_message(
                                        request_id,
                                        session_id,
                                        content,
                                        AppendMessageMode::StreamingFrames(sender),
                                    ))
                                    .await
                                }),
                            ));
                        }
                        continue 'serving;
                    }
                    let peer = channel.peer_identity().clone();
                    let mut request_ctx = ConnectionContext {
                        writer: &mut writer,
                        channel: &mut channel,
                    };
                    let cancellation_session = match &frame.message {
                        Message::Command(
                            Command::Execute { session_id, .. }
                            | Command::AppendMessage { session_id, .. },
                        ) => Some(*session_id),
                        _ => None,
                    };
                    let handling = self.handle(frame, &peer, &mut request_ctx);
                    tokio::pin!(handling);
                    let response = ::tokio::select! {
                        response = &mut handling => response,
                        _ = shutdown.changed() => {
                            let Some(session_id) = cancellation_session else {break;};
                            if !self.cancel_active_tool(session_id)? {
                                break;
                            }
                            match ::tokio::time::timeout(
                                TOOL_CANCELLATION_CLEANUP_TIMEOUT,
                                &mut handling,
                            )
                            .await
                            {
                                Ok(Ok(_response)) => break,
                                Ok(Err(error)) if is_expected_execution_cancellation(&error) => break,
                                Ok(Err(error)) => return Err(error),
                                Err(error) => return Err(master_err!(
                                    Lifecycle,
                                    "model tool cleanup timed out during shutdown",
                                    error,
                                )),
                            }
                        },
                    };
                    let (response, close_after_response) = match response {
                        Ok(response) => (response, false),
                        Err(error) => {
                            warn!(
                                kind = ?error.kind(),
                                error = %error.message(),
                                "master command handling failed"
                            );
                            (
                                Frame::new(Message::Error {
                                    request_id,
                                    error: wire_error(&error),
                                }),
                                error.kind() == ErrorKind::Resource,
                            )
                        }
                    };
                    (response, close_after_response, request_id)
                }
                Ok(IncomingFrame::TextResourceLimit(error)) => (
                    Frame::new(Message::Error {
                        request_id: None,
                        error,
                    }),
                    true,
                    None,
                ),
                Err(error) => return Err(error),
            };
            let plaintext = match encode_outbound_frame(&self.codec, &response) {
                Ok(plaintext) => plaintext,
                Err(error) if error.kind() == ErrorKind::Resource => {
                    close_after_response = true;
                    let error_response = Frame::new(Message::Error {
                        request_id,
                        error: wire_error(&error),
                    });
                    encode_outbound_frame(&self.codec, &error_response).map_err(|error| {
                        master_err!(Codec, "master failed to encode resource error", error,)
                    })?
                }
                Err(error) => return Err(error),
            };
            let bytes = channel.encrypt(&plaintext).map_err(|error| {
                master_err!(SecureChannel, "master failed to encrypt response", error,)
            })?;
            ::tokio::select! {
                result = writer.send_until(
                    bytes.into(),
                    operation_deadline(self.config.io_timeout()),
                ) => result
                    .map_err(|error| {
                        master_err!(Transport, "master failed to send a response", error,)
                    })?,
                _ = shutdown.changed() => return Ok(()),
            }
            if close_after_response {
                break;
            }
            // A successful pairing changes this live connection into a
            // trusted collaborator without requiring a reconnect.
            if queue_subscription.is_none() && self.security.is_trusted(channel.peer_identity())? {
                queue_subscription = Some(self.subscribe_queue_changes(channel.peer_identity())?);
                approval_subscription = Some(self.approvals.subscribe()?);
            }
        }
        drop(approval_subscription.take());
        legacy_chunks.close();
        // No legacy worker is detached. Cooperative process cancellation is
        // followed by a bounded drain before dropping the generation future.
        if let Some((_request_id, session_id, mut future)) = legacy_turn.take() {
            let cancelled_tool = self.cancel_active_tool(session_id)?;
            if !closing_for_shutdown || cancelled_tool {
                match tokio::time::timeout(TOOL_CANCELLATION_CLEANUP_TIMEOUT, &mut future).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) if is_expected_execution_cancellation(&error) => {}
                    Ok(Err(error)) => return Err(error),
                    Err(error) => {
                        return Err(master_err!(
                            Lifecycle,
                            "legacy chat cleanup timed out",
                            error
                        ));
                    }
                }
            }
        }
        if let Some(error) = connection_fault {
            return Err(error);
        }
        debug!(
            peer = %peer_fingerprint(channel.peer_identity()),
            "master closing a client connection"
        );
        ::tokio::select! {
            result = writer.close_until(operation_deadline(self.config.io_timeout())) => result
                .map_err(|error| master_err!(Transport, "master failed to close a client", error,)),
            _ = shutdown.changed() => Ok(()),
        }
    }

    async fn handle(
        &self,
        frame: Frame,
        peer: &PeerIdentity,
        ctx: &mut ConnectionContext<'_>,
    ) -> Result<Frame, Error> {
        frame
            .validate()
            .map_err(|error| master_err!(Protocol, "master rejected protocol frame", error,))?;
        match frame.message {
            Message::Command(Command::AppendMessage {
                request_id,
                session_id,
                content,
            }) if !self.queue_enabled => {
                self.security.require_trusted(peer)?;
                let _generation_guard = self.legacy_message_generation.lock().await;
                Box::pin(self.handle_append_message(
                    request_id,
                    session_id,
                    content,
                    AppendMessageMode::Streaming(ctx.reborrow()),
                ))
                .await
            }
            Message::Command(command) => self.handle_command(command, peer).await,
            Message::Resume(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume(request).await
            }
            Message::ResumeQueue(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume_queue(request).await
            }
            Message::ToolApprovalRequest(_) | Message::ToolApprovalList(_) | Message::ToolApprovalResolved(_) | Message::WorkspaceInspection(_) | Message::WorkspaceResult(_) | Message::WorkspaceArtifact(_) | Message::Event(_)
            | Message::CommandEvent(_)
            | Message::Pairing(_)
            | Message::ChatResponse(_)
            | Message::ChatResponseChunk(_)
            | Message::ExecutionResponse(_)
            | Message::Sync(_)
            | Message::SessionList(_)
            | Message::ModelProfileList(_)
            // Queue push delivery is not yet wired into the master (planned
            // for a later unit); reject these like any other non-request
            // message.
            | Message::QueueAccepted(_)
            | Message::QueueSnapshot(_)
            | Message::QueueItemDetail(_)
            | Message::QueueChanged(_)
            | Message::QueueSync(_)
            | Message::Error { .. } => {
                Err(master_err!(Protocol, "message is not a client request"))
            }
        }
    }

    pub(crate) async fn handle_command(
        &self,
        command: Command,
        peer: &PeerIdentity,
    ) -> Result<Frame, Error> {
        // Keep one command's state off the connection and caller stacks.
        Box::pin(self.dispatch_command(command, peer)).await
    }

    async fn dispatch_command(
        &self,
        command: Command,
        peer: &PeerIdentity,
    ) -> Result<Frame, Error> {
        // Legacy immediate commands retain their wire spelling, but their
        // acceptance semantics are now the same durable queue admission as
        // the explicit enqueue commands.
        let command = match command {
            Command::Execute {
                request_id,
                session_id,
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            } if self.queue_enabled => Command::EnqueueExecute {
                request_id,
                session_id,
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            },
            command => command,
        };
        match command {
            Command::ListToolApprovals {
                request_id,
                session_id,
            } => {
                self.security.require_trusted(peer)?;
                Ok(Frame::new(Message::ToolApprovalList(
                    protocol::ToolApprovalList {
                        request_id,
                        session_id,
                        pending: self.approvals.list(session_id)?,
                    },
                )))
            }
            Command::RespondToolApproval {
                request_id,
                session_id,
                approval_id,
                tool_call_id,
                decision,
            } => {
                self.security.require_trusted(peer)?;
                self.approvals
                    .respond(session_id, approval_id, &tool_call_id, decision)?;
                Ok(Frame::new(Message::ToolApprovalResolved(
                    protocol::ToolApprovalResolved {
                        request_id,
                        session_id,
                        approval_id,
                        decision,
                    },
                )))
            }
            Command::InspectWorkspace {
                request_id,
                session_id,
            } => {
                self.security.require_trusted(peer)?;
                let runtime = self
                    .execution
                    .as_ref()
                    .ok_or_else(|| master_err!(Unavailable, "local execution is not configured"))?;
                let inspection = runtime.inspect_workspace(session_id).await?;
                Ok(Frame::new(Message::WorkspaceInspection(
                    protocol::WorkspaceInspection {
                        request_id,
                        session_id,
                        base_revision: inspection.base_revision,
                        head_revision: inspection.head_revision,
                        branch: inspection.branch,
                        path: inspection.path,
                        status: inspection.status,
                        diff: inspection.diff,
                        truncated: inspection.truncated,
                    },
                )))
            }
            Command::CommitWorkspace {
                request_id,
                session_id,
                message,
            } => {
                self.security.require_trusted(peer)?;
                let runtime = self
                    .execution
                    .as_ref()
                    .ok_or_else(|| master_err!(Unavailable, "local execution is not configured"))?;
                let revision = runtime
                    .commit_workspace(session_id, request_id, message)
                    .await?;
                Ok(Frame::new(Message::WorkspaceResult(
                    protocol::WorkspaceResult {
                        request_id,
                        session_id,
                        revision,
                    },
                )))
            }
            Command::ApplyWorkspace {
                request_id,
                session_id,
            } => {
                self.security.require_trusted(peer)?;
                let runtime = self
                    .execution
                    .as_ref()
                    .ok_or_else(|| master_err!(Unavailable, "local execution is not configured"))?;
                let revision = runtime.apply_workspace(session_id, request_id).await?;
                Ok(Frame::new(Message::WorkspaceResult(
                    protocol::WorkspaceResult {
                        request_id,
                        session_id,
                        revision,
                    },
                )))
            }
            Command::ReadWorkspaceArtifact {
                request_id,
                session_id,
                path,
            } => {
                self.security.require_trusted(peer)?;
                let runtime = self
                    .execution
                    .as_ref()
                    .ok_or_else(|| master_err!(Unavailable, "local execution is not configured"))?;
                let content = runtime
                    .read_workspace_artifact(session_id, path.clone())
                    .await?;
                Ok(Frame::new(Message::WorkspaceArtifact(
                    protocol::WorkspaceArtifact {
                        request_id,
                        session_id,
                        path,
                        content,
                    },
                )))
            }
            Command::CleanupWorkspace {
                request_id,
                session_id,
            } => {
                self.security.require_trusted(peer)?;
                let runtime = self
                    .execution
                    .as_ref()
                    .ok_or_else(|| master_err!(Unavailable, "local execution is not configured"))?;
                runtime.cleanup_workspace(session_id).await?;
                Ok(Frame::new(Message::WorkspaceResult(
                    protocol::WorkspaceResult {
                        request_id,
                        session_id,
                        revision: String::new(),
                    },
                )))
            }
            Command::Pair { request_id, code } => {
                self.handle_pair(RequestId::from_uuid(request_id), code, peer)
                    .await
            }
            Command::CreateSession { request_id } => {
                self.security.require_trusted(peer)?;
                let semantic_request_id = RequestId::from_uuid(request_id);
                let command_identity = Command::CreateSession { request_id }.identity();
                let result = match self
                    .service
                    .created_session(semantic_request_id, command_identity)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not recover session creation", error,)
                    })? {
                    Some(result) => result,
                    None => {
                        let session_id = SessionId::new().map_err(|error| {
                            master_err!(Entropy, "failed to generate session identifier", error,)
                        })?;
                        let project_id = ProjectId::new().map_err(|error| {
                            master_err!(Entropy, "failed to generate project identifier", error,)
                        })?;
                        self.service
                            .start_session_command(
                                semantic_request_id,
                                command_identity,
                                session_id,
                                project_id,
                                Timestamp::now_utc(),
                            )
                            .await
                            .map_err(|error| {
                                master_err!(Service, "master could not create a session", error,)
                            })?
                    }
                };
                let session_id = result.session().id();
                let event =
                    result.session().events().first().ok_or_else(|| {
                        master_err!(Service, "created session has no initial event")
                    })?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id: session_id.into(),
                    event: to_wire_event(event),
                })))
            }
            Command::ListSessions {
                request_id,
                after,
                page_sessions,
            } => {
                self.security.require_trusted(peer)?;
                let after = (after != id_base::Id::nil()).then(|| SessionId::from_uuid(after));
                let page_sessions = usize::try_from(page_sessions).map_err(|error| {
                    master_err!(Protocol, "list sessions page size is invalid", error,)
                })?;
                let page = self
                    .service
                    .list_sessions(after, page_sessions)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not list sessions", error,)
                    })?;
                let sessions = page
                    .sessions()
                    .iter()
                    .map(|summary| protocol::WireSessionSummary {
                        session_id: summary.id().into(),
                        project_id: summary.project_id().into(),
                        created_at: protocol::WireTimestamp::from_timestamp(summary.created_at()),
                        status: summary.status().as_str().to_owned(),
                    })
                    .collect();
                Ok(Frame::new(Message::SessionList(
                    protocol::SessionListResponse {
                        request_id,
                        sessions,
                        has_more: page.has_more(),
                    },
                )))
            }
            Command::ListModelProfiles {
                request_id,
                session_id,
            } => {
                self.security.require_trusted(peer)?;
                let snapshot = self
                    .service
                    .session(SessionId::from_uuid(session_id))
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not load the session", error,)
                    })?;
                let profiles = self.model_profiles.read().map_err(|_lock_error| {
                    master_err!(Lifecycle, "model profile registry lock is poisoned")
                })?;
                let active = snapshot
                    .model_profile()
                    .unwrap_or(profiles.default_profile.as_str());
                Ok(Frame::new(Message::ModelProfileList(
                    protocol::ModelProfileListResponse {
                        request_id,
                        session_id,
                        profiles: profiles.wire_profiles(Some(active)),
                    },
                )))
            }
            Command::SelectModelProfile {
                request_id,
                session_id,
                profile,
            } => {
                self.security.require_trusted(peer)?;
                if !self
                    .model_profiles
                    .read()
                    .map_err(|_lock_error| {
                        master_err!(Lifecycle, "model profile registry lock is poisoned")
                    })?
                    .contains(&profile)
                {
                    return Err(master_err!(
                        Unavailable,
                        "selected model profile is not configured"
                    ));
                }
                let identity = Command::SelectModelProfile {
                    request_id,
                    session_id,
                    profile: profile.clone(),
                }
                .identity();
                if self.queue_enabled {
                    let accepted = self
                        .queue
                        .enqueue_select_model_profile(
                            SessionId::from_uuid(session_id),
                            RequestId::from_uuid(request_id),
                            identity,
                            profile,
                        )
                        .await
                        .map_err(|error| {
                            master_err!(
                                Service,
                                "master could not enqueue model profile selection",
                                error
                            )
                        })?;
                    if !accepted.replayed() {
                        self.broadcast_queue_summary(accepted.item().summary())
                            .await;
                    }
                    self.queue_notify.notify_one();
                    return Ok(queue_accepted_frame(request_id, &accepted));
                }
                let outcome = self
                    .service
                    .select_model_profile_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        Command::SelectModelProfile {
                            request_id,
                            session_id,
                            profile: profile.clone(),
                        }
                        .identity(),
                        Timestamp::now_utc(),
                        profile,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not select a model profile", error,)
                    })?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id,
                    event: to_wire_event(outcome.event()),
                })))
            }
            Command::AddOpenRouterModelProfile {
                request_id,
                session_id,
                profile,
                model,
                api_key,
            } => {
                self.security.require_trusted(peer)?;
                let _configuration = self.model_profile_configuration.lock().await;
                let command_identity = Command::AddOpenRouterModelProfile {
                    request_id,
                    session_id,
                    profile: profile.clone(),
                    model: model.clone(),
                    api_key: api_key.clone(),
                }
                .identity();
                let selection_profile = profile.clone();
                let snapshot = self
                    .service
                    .session(SessionId::from_uuid(session_id))
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not load the session", error,)
                    })?;
                let (config_path, credentials_path) = configured_model_paths()?;
                if clear_completed_profile_selection_intent(
                    &self.security.task_owner,
                    &config_path,
                    session_id,
                    request_id,
                    command_identity,
                    &selection_profile,
                    snapshot.status(),
                )
                .await?
                {
                    return Err(master_err!(
                        Service,
                        "model profile selection cannot be applied to a completed session"
                    ));
                }
                if let Some(existing_identity) = self
                    .service
                    .command_identity(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(
                            Service,
                            "master could not recover model profile selection",
                            error
                        )
                    })?
                {
                    if existing_identity != command_identity {
                        return Err(master_err!(
                            Service,
                            "model profile request id conflicts with a prior command"
                        ));
                    }
                    let outcome = self
                        .service
                        .select_model_profile_command(
                            SessionId::from_uuid(session_id),
                            RequestId::from_uuid(request_id),
                            command_identity,
                            Timestamp::now_utc(),
                            selection_profile.clone(),
                        )
                        .await
                        .map_err(|error| {
                            master_err!(
                                Service,
                                "master could not replay model profile selection",
                                error
                            )
                        })?;
                    let profile_for_clear = selection_profile.clone();
                    run_owned_profile_task(&self.security.task_owner, move || {
                        clear_model_profile_selection_intent(
                            &config_path,
                            session_id,
                            request_id,
                            command_identity,
                            &profile_for_clear,
                        )
                    })
                    .await?;
                    return Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                        request_id,
                        session_id,
                        event: to_wire_event(outcome.event()),
                    })));
                }
                let config_path_for_clear = config_path.clone();
                let registry = run_owned_profile_task(&self.security.task_owner, move || {
                    prepare_openrouter_model_profile_selection(
                        ProfileSelectionRequest {
                            config_path,
                            credentials_path,
                            session_id,
                            request_id,
                            command_identity,
                            alias: profile,
                        },
                        model,
                        api_key.as_str().to_owned(),
                    )
                })
                .await?;
                {
                    let mut active = self.model_profiles.write().map_err(|_lock_error| {
                        master_err!(Lifecycle, "model profile registry lock is poisoned")
                    })?;
                    *active = registry;
                }
                let outcome = match self
                    .service
                    .select_model_profile_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        command_identity,
                        Timestamp::now_utc(),
                        selection_profile.clone(),
                    )
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        let snapshot = self
                            .service
                            .session(SessionId::from_uuid(session_id))
                            .await
                            .map_err(|reload_error| {
                                master_err!(
                                    Service,
                                    "master could not determine model profile selection outcome",
                                    reload_error
                                )
                            })?;
                        if snapshot.status() == SessionStatus::Completed {
                            let profile_for_clear = selection_profile.clone();
                            let config_for_clear = config_path_for_clear.clone();
                            run_owned_profile_task(&self.security.task_owner, move || {
                                clear_model_profile_selection_intent(
                                    &config_for_clear,
                                    session_id,
                                    request_id,
                                    command_identity,
                                    &profile_for_clear,
                                )
                            })
                            .await?;
                            return Err(master_err!(
                                Service,
                                "model profile selection cannot be applied to a completed session",
                                error
                            ));
                        }
                        return Err(master_err!(
                            Service,
                            "profile saved, but model selection failed",
                            error
                        ));
                    }
                };
                run_owned_profile_task(&self.security.task_owner, move || {
                    clear_model_profile_selection_intent(
                        &config_path_for_clear,
                        session_id,
                        request_id,
                        command_identity,
                        &selection_profile,
                    )
                })
                .await?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id,
                    event: to_wire_event(outcome.event()),
                })))
            }
            Command::AddModelProfile {
                request_id,
                session_id,
                profile,
                configuration,
                api_key,
            } => {
                self.security.require_trusted(peer)?;
                let _configuration_lock = self.model_profile_configuration.lock().await;
                let command_identity = Command::AddModelProfile {
                    request_id,
                    session_id,
                    profile: profile.clone(),
                    configuration: configuration.clone(),
                    api_key: api_key.clone(),
                }
                .identity();
                let selection_profile = profile.clone();
                let snapshot = self
                    .service
                    .session(SessionId::from_uuid(session_id))
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not load the session", error)
                    })?;
                let (config_path, credentials_path) = configured_model_paths()?;
                if clear_completed_profile_selection_intent(
                    &self.security.task_owner,
                    &config_path,
                    session_id,
                    request_id,
                    command_identity,
                    &selection_profile,
                    snapshot.status(),
                )
                .await?
                {
                    return Err(master_err!(
                        Service,
                        "model profile selection cannot be applied to a completed session"
                    ));
                }
                if let Some(existing_identity) = self
                    .service
                    .command_identity(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(
                            Service,
                            "master could not recover model profile selection",
                            error
                        )
                    })?
                {
                    if existing_identity != command_identity {
                        return Err(master_err!(
                            Service,
                            "model profile request id conflicts with a prior command"
                        ));
                    }
                    let outcome = self
                        .service
                        .select_model_profile_command(
                            SessionId::from_uuid(session_id),
                            RequestId::from_uuid(request_id),
                            command_identity,
                            Timestamp::now_utc(),
                            selection_profile.clone(),
                        )
                        .await
                        .map_err(|error| {
                            master_err!(
                                Service,
                                "master could not replay model profile selection",
                                error
                            )
                        })?;
                    let profile_for_clear = selection_profile.clone();
                    run_owned_profile_task(&self.security.task_owner, move || {
                        clear_model_profile_selection_intent(
                            &config_path,
                            session_id,
                            request_id,
                            command_identity,
                            &profile_for_clear,
                        )
                    })
                    .await?;
                    return Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                        request_id,
                        session_id,
                        event: to_wire_event(outcome.event()),
                    })));
                }
                let config_path_for_clear = config_path.clone();
                let registry = run_owned_profile_task(&self.security.task_owner, move || {
                    prepare_model_profile_selection(
                        ProfileSelectionRequest {
                            config_path,
                            credentials_path,
                            session_id,
                            request_id,
                            command_identity,
                            alias: profile,
                        },
                        configuration,
                        api_key.as_str().to_owned(),
                    )
                })
                .await?;
                {
                    let mut active = self.model_profiles.write().map_err(|_lock_error| {
                        master_err!(Lifecycle, "model profile registry lock is poisoned")
                    })?;
                    *active = registry;
                }
                let outcome = match self
                    .service
                    .select_model_profile_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        command_identity,
                        Timestamp::now_utc(),
                        selection_profile.clone(),
                    )
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        let snapshot = self
                            .service
                            .session(SessionId::from_uuid(session_id))
                            .await
                            .map_err(|reload_error| {
                                master_err!(
                                    Service,
                                    "master could not determine model profile selection outcome",
                                    reload_error
                                )
                            })?;
                        if snapshot.status() == SessionStatus::Completed {
                            let profile_for_clear = selection_profile.clone();
                            let config_for_clear = config_path_for_clear.clone();
                            run_owned_profile_task(&self.security.task_owner, move || {
                                clear_model_profile_selection_intent(
                                    &config_for_clear,
                                    session_id,
                                    request_id,
                                    command_identity,
                                    &profile_for_clear,
                                )
                            })
                            .await?;
                            return Err(master_err!(
                                Service,
                                "model profile selection cannot be applied to a completed session",
                                error
                            ));
                        }
                        return Err(master_err!(
                            Service,
                            "profile saved, but model selection failed",
                            error
                        ));
                    }
                };
                run_owned_profile_task(&self.security.task_owner, move || {
                    clear_model_profile_selection_intent(
                        &config_path_for_clear,
                        session_id,
                        request_id,
                        command_identity,
                        &selection_profile,
                    )
                })
                .await?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id,
                    event: to_wire_event(outcome.event()),
                })))
            }
            Command::AppendMessage {
                request_id,
                session_id,
                content,
            } => {
                self.security.require_trusted(peer)?;
                let identity = Command::AppendMessage {
                    request_id,
                    session_id,
                    content: content.clone(),
                }
                .identity();
                if !self.queue_enabled {
                    // Keep the in-process compatibility path usable for
                    // endpoints that have not been given a queue repository
                    // (notably lightweight callers and fixtures). Production
                    // configured endpoints always admit through the queue.
                    let _generation_guard = self.legacy_message_generation.lock().await;
                    return Box::pin(self.handle_append_message(
                        request_id,
                        session_id,
                        content,
                        AppendMessageMode::NonStreaming,
                    ))
                    .await;
                }
                self.enqueue_message(request_id, session_id, content, identity)
                    .await
            }
            Command::CreateCheckpoint {
                request_id,
                session_id,
                label,
            } => {
                self.security.require_trusted(peer)?;
                let identity = Command::CreateCheckpoint {
                    request_id,
                    session_id,
                    label: label.clone(),
                }
                .identity();
                if self.queue_enabled {
                    let accepted = self
                        .queue
                        .enqueue_checkpoint(
                            SessionId::from_uuid(session_id),
                            RequestId::from_uuid(request_id),
                            identity,
                            label,
                        )
                        .await
                        .map_err(|error| {
                            master_err!(Service, "master could not enqueue checkpoint", error)
                        })?;
                    if !accepted.replayed() {
                        self.broadcast_queue_summary(accepted.item().summary())
                            .await;
                    }
                    self.queue_notify.notify_one();
                    return Ok(queue_accepted_frame(request_id, &accepted));
                }
                let outcome = self
                    .service
                    .create_checkpoint_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        Command::CreateCheckpoint {
                            request_id,
                            session_id,
                            label: label.clone(),
                        }
                        .identity(),
                        Timestamp::now_utc(),
                        label,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not create a checkpoint", error,)
                    })?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id,
                    event: to_wire_event(outcome.event()),
                })))
            }
            Command::CompleteSession {
                request_id,
                session_id,
            } => {
                self.security.require_trusted(peer)?;
                let identity = Command::CompleteSession {
                    request_id,
                    session_id,
                }
                .identity();
                if self.queue_enabled {
                    let accepted = self
                        .queue
                        .enqueue_complete_session(
                            SessionId::from_uuid(session_id),
                            RequestId::from_uuid(request_id),
                            identity,
                        )
                        .await
                        .map_err(|error| {
                            master_err!(
                                Service,
                                "master could not enqueue session completion",
                                error
                            )
                        })?;
                    if !accepted.replayed() {
                        self.broadcast_queue_summary(accepted.item().summary())
                            .await;
                    }
                    self.queue_notify.notify_one();
                    return Ok(queue_accepted_frame(request_id, &accepted));
                }
                let outcome = self
                    .service
                    .complete_session_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        Command::CompleteSession {
                            request_id,
                            session_id,
                        }
                        .identity(),
                        Timestamp::now_utc(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not complete a session", error,)
                    })?;
                Ok(Frame::new(Message::CommandEvent(CommandEventResponse {
                    request_id,
                    session_id,
                    event: to_wire_event(outcome.event()),
                })))
            }
            Command::Execute {
                request_id,
                session_id,
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            } => {
                self.security.require_trusted(peer)?;
                let runtime = self
                    .execution
                    .as_ref()
                    .ok_or_else(|| master_err!(Unavailable, "local execution is not configured"))?;
                if workspace != runtime.workspace.as_str() {
                    return Err(master_err!(
                        Protocol,
                        "execution workspace is not available"
                    ));
                }
                info!(
                    session = %session_id,
                    workspace = %workspace,
                    revision = %revision,
                    program = %program,
                    "execution requested"
                );
                // This lock covers recovery, execution, and commit so live
                // duplicates cannot start a second process. Durable storage is
                // the authority across restarts.
                let semantic_request = RequestId::from_uuid(request_id);
                let semantic_session = SessionId::from_uuid(session_id);
                // Round-trip the payload through one `Command::Execute` value
                // to compute its identity, then reclaim the owned fields for
                // the rest of this arm instead of cloning each of them.
                let identity_command = Command::Execute {
                    request_id,
                    session_id,
                    workspace,
                    revision,
                    program,
                    arguments,
                    directory,
                    environment,
                    timeout_ms,
                    output_limit,
                };
                let identity = identity_command.identity();
                let Command::Execute {
                    revision,
                    program,
                    arguments,
                    directory,
                    environment,
                    ..
                } = identity_command
                else {
                    return Err(master_err!(
                        Lifecycle,
                        "execution identity round-trip lost its command variant"
                    ));
                };
                if let Some(event) = self
                    .service
                    .execution_result(semantic_session, semantic_request)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not recover execution result", error,)
                    })?
                {
                    let event_log::EventPayload::ExecutionResult(result) = event.payload() else {
                        return Err(master_err!(
                            Service,
                            "execution lookup returned another event type"
                        ));
                    };
                    if result.command_identity() != identity {
                        return Err(master_err!(
                            Service,
                            "execution request id conflicts with a committed command"
                        ));
                    }
                    return Ok(execution_response_frame(
                        request_id, session_id, &event, result,
                    ));
                }
                if self
                    .service
                    .command_identity(semantic_session, semantic_request)
                    .await
                    .map_err(|error| {
                        master_err!(
                            Service,
                            "master could not preflight execution request",
                            error,
                        )
                    })?
                    .is_some()
                {
                    return Err(master_err!(
                        Service,
                        "execution request id is already used by another command"
                    ));
                }
                // Admission checks session existence/lifecycle before creating
                // any worktree or process.
                let snapshot = self
                    .service
                    .session(semantic_session)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "execution session is unavailable", error,)
                    })?;
                if snapshot.status() != session::SessionStatus::Active {
                    return Err(master_err!(Lifecycle, "execution session is complete"));
                }
                runtime
                    .validate_session_revision(session_id, &revision)
                    .await?;
                match self
                    .service
                    .reserve_execution_attempt(semantic_session, semantic_request, identity)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not reserve execution attempt", error,)
                    })? {
                    session::ExecutionAttemptReservation::New => {}
                    session::ExecutionAttemptReservation::Existing => {
                        // A concurrent first caller may have committed after
                        // the earlier replay preflight. Recheck once under the
                        // reservation outcome before reporting uncertainty.
                        if let Some(event) = self
                            .service
                            .execution_result(semantic_session, semantic_request)
                            .await
                            .map_err(|error| {
                                master_err!(
                                    Service,
                                    "master could not recover execution result",
                                    error,
                                )
                            })?
                        {
                            let event_log::EventPayload::ExecutionResult(result) = event.payload()
                            else {
                                return Err(master_err!(
                                    Service,
                                    "execution lookup returned another event type"
                                ));
                            };
                            if result.command_identity() != identity {
                                return Err(master_err!(
                                    Service,
                                    "execution request id conflicts with a committed command"
                                ));
                            }
                            return Ok(execution_response_frame(
                                request_id, session_id, &event, result,
                            ));
                        }
                        return Err(master_err!(
                            Service,
                            "execution outcome is uncertain because a prior attempt may have run",
                        ));
                    }
                }
                let mut command = CommandRequest::new(
                    program,
                    arguments.into_iter().map(Into::into).collect(),
                    Duration::from_millis(timeout_ms),
                    output_limit,
                )
                .map_err(|error| master_err!(Protocol, "execution command is invalid", error,))?;
                if let Some(directory) = directory {
                    command = command.with_directory(RelativeDirectory::new(directory).map_err(
                        |error| master_err!(Protocol, "execution directory is invalid", error,),
                    )?);
                }
                for (key, value) in environment {
                    command = command.with_environment(key, value).map_err(|error| {
                        master_err!(Protocol, "execution environment is invalid", error,)
                    })?;
                }
                let cancellation = Cancellation::default();
                let _active_execution = runtime.install_execution_cancellation(
                    format!("execution/{session_id}/{request_id}"),
                    cancellation.clone(),
                )?;
                let command_result = runtime
                    .execute_session_command(session_id, command, cancellation)
                    .await?;
                let stdout_artifact =
                    store_execution_output(&runtime.blobs, command_result.stdout(), output_limit)
                        .await?;
                let stderr_artifact =
                    store_execution_output(&runtime.blobs, command_result.stderr(), output_limit)
                        .await?;
                let result = execution_event_result(
                    semantic_request,
                    identity,
                    &command_result,
                    stdout_artifact,
                    stderr_artifact,
                )?;
                let outcome = self
                    .service
                    .append_execution_result(
                        semantic_session,
                        semantic_request,
                        identity,
                        Timestamp::now_utc(),
                        result,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not persist execution result", error,)
                    })?;
                let event_log::EventPayload::ExecutionResult(result) = outcome.event().payload()
                else {
                    return Err(master_err!(
                        Service,
                        "execution append returned another event type"
                    ));
                };
                Ok(execution_response_frame(
                    request_id,
                    session_id,
                    outcome.event(),
                    result,
                ))
            }
            Command::Resume(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume(request).await
            }
            Command::EnqueueMessage {
                request_id,
                session_id,
                content,
            } => {
                self.security.require_trusted(peer)?;
                let identity = Command::EnqueueMessage {
                    request_id,
                    session_id,
                    content: content.clone(),
                }
                .identity();
                self.enqueue_message(request_id, session_id, content, identity)
                    .await
            }
            Command::EnqueueExecute {
                request_id,
                session_id,
                workspace,
                revision,
                program,
                arguments,
                directory,
                environment,
                timeout_ms,
                output_limit,
            } => {
                self.security.require_trusted(peer)?;
                let identity = Command::EnqueueExecute {
                    request_id,
                    session_id,
                    workspace: workspace.clone(),
                    revision: revision.clone(),
                    program: program.clone(),
                    arguments: arguments.clone(),
                    directory: directory.clone(),
                    environment: environment.clone(),
                    timeout_ms,
                    output_limit,
                }
                .identity();
                let snapshot = self
                    .service
                    .session(SessionId::from_uuid(session_id))
                    .await
                    .map_err(|error| {
                        master_err!(Service, "execution session is unavailable", error)
                    })?;
                if snapshot.status() != SessionStatus::Active {
                    return Err(master_err!(Lifecycle, "execution session is complete"));
                }
                let accepted = self
                    .queue
                    .enqueue_execute(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        identity,
                        workspace,
                        revision,
                        program,
                        arguments,
                        directory,
                        environment,
                        timeout_ms,
                        output_limit,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not enqueue execution", error)
                    })?;
                if !accepted.replayed() {
                    self.broadcast_queue_summary(accepted.item().summary())
                        .await;
                }
                self.queue_notify.notify_one();
                Ok(queue_accepted_frame(request_id, &accepted))
            }
            Command::ListQueue {
                request_id,
                after,
                page_items,
            } => {
                self.security.require_trusted(peer)?;
                let after = after.map(session::QueueItemId::from_uuid);
                let page_items = usize::try_from(page_items).map_err(|error| {
                    master_err!(Protocol, "list queue page size is invalid", error,)
                })?;
                let page = self.queue.list(after, page_items).await.map_err(|error| {
                    master_err!(Service, "master could not list the queue", error,)
                })?;
                let items = page
                    .items()
                    .iter()
                    .map(to_wire_queue_item_summary)
                    .collect();
                Ok(Frame::new(Message::QueueSnapshot(
                    protocol::QueueSnapshotResponse {
                        request_id,
                        items,
                        queue_revision: page.queue_revision().value(),
                        has_more: page.has_more(),
                        cursor: page.cursor().value(),
                    },
                )))
            }
            Command::GetQueueItem {
                request_id,
                item_id,
            } => {
                self.security.require_trusted(peer)?;
                let item_id = session::QueueItemId::from_uuid(item_id);
                let detail = self
                    .queue
                    .load_detail(item_id)
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not load queue item", error)
                    })?
                    .ok_or_else(|| master_err!(Service, "queue item was not found"))?;
                Ok(Frame::new(Message::QueueItemDetail(
                    protocol::QueueItemDetailResponse {
                        request_id,
                        item: to_wire_queue_item_summary(detail.summary()),
                        payload: protocol::WireQueueItemPayload::from(detail.payload().clone()),
                    },
                )))
            }
            // Queue mutation commands below only check trust, not ownership:
            // all paired peers share full queue access by design, and there
            // is no per-item ACL. Any trusted device can move, replace, or
            // cancel any other device's queue items.
            Command::MoveQueueItemRelative {
                request_id,
                item_id,
                expected_queue_revision,
                expected_item_revision,
                anchor,
            } => {
                self.security.require_trusted(peer)?;
                let item_id = session::QueueItemId::from_uuid(item_id);
                let expected_queue_revision = queue_revision_from_wire(expected_queue_revision)?;
                let expected_item_revision = queue_revision_from_wire(expected_item_revision)?;
                let command_identity = Command::MoveQueueItemRelative {
                    request_id,
                    item_id: item_id.into_uuid(),
                    expected_queue_revision: expected_queue_revision.value(),
                    expected_item_revision: expected_item_revision.value(),
                    anchor,
                }
                .identity();
                let change = self
                    .queue
                    .move_relative_item_idempotent(
                        IdempotencyKey::new(RequestId::from_uuid(request_id), command_identity),
                        item_id,
                        expected_queue_revision,
                        expected_item_revision,
                        queue_move_anchor_from_wire(anchor),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not move the queue item", error)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(queue_changed_frame(Some(request_id), &change))
            }
            Command::MoveQueueItem {
                request_id,
                item_id,
                expected_queue_revision,
                expected_item_revision,
                position,
            } => {
                self.security.require_trusted(peer)?;
                let item_id = session::QueueItemId::from_uuid(item_id);
                let expected_queue_revision = queue_revision_from_wire(expected_queue_revision)?;
                let expected_item_revision = queue_revision_from_wire(expected_item_revision)?;
                let position = session::QueuePosition::new(position).map_err(|error| {
                    master_err!(Protocol, "move queue item position is invalid", error,)
                })?;
                let command_identity = Command::MoveQueueItem {
                    request_id,
                    item_id: item_id.into_uuid(),
                    expected_queue_revision: expected_queue_revision.value(),
                    expected_item_revision: expected_item_revision.value(),
                    position: position.value(),
                }
                .identity();
                let change = self
                    .queue
                    .move_item_idempotent(
                        IdempotencyKey::new(RequestId::from_uuid(request_id), command_identity),
                        item_id,
                        expected_queue_revision,
                        expected_item_revision,
                        position,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not move the queue item", error,)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(queue_changed_frame(Some(request_id), &change))
            }
            Command::ReplaceQueueItem {
                request_id,
                item_id,
                expected_queue_revision,
                expected_item_revision,
                payload,
            } => {
                self.security.require_trusted(peer)?;
                let item_id = session::QueueItemId::from_uuid(item_id);
                let expected_queue_revision = queue_revision_from_wire(expected_queue_revision)?;
                let expected_item_revision = queue_revision_from_wire(expected_item_revision)?;
                let command_identity = Command::ReplaceQueueItem {
                    request_id,
                    item_id: item_id.into_uuid(),
                    expected_queue_revision: expected_queue_revision.value(),
                    expected_item_revision: expected_item_revision.value(),
                    payload: payload.clone(),
                }
                .identity();
                let payload = queue_payload_from_wire(payload)?;
                let change = self
                    .queue
                    .replace_item_idempotent(
                        IdempotencyKey::new(RequestId::from_uuid(request_id), command_identity),
                        item_id,
                        expected_queue_revision,
                        expected_item_revision,
                        payload,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not replace the queue item", error,)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(queue_changed_frame(Some(request_id), &change))
            }
            Command::CancelQueueItem {
                request_id,
                item_id,
                expected_queue_revision,
                expected_item_revision,
            } => {
                self.security.require_trusted(peer)?;
                let item_id = session::QueueItemId::from_uuid(item_id);
                let expected_queue_revision = queue_revision_from_wire(expected_queue_revision)?;
                let expected_item_revision = queue_revision_from_wire(expected_item_revision)?;
                let command_identity = Command::CancelQueueItem {
                    request_id,
                    item_id: item_id.into_uuid(),
                    expected_queue_revision: expected_queue_revision.value(),
                    expected_item_revision: expected_item_revision.value(),
                }
                .identity();
                let change = self
                    .queue
                    .cancel_item_idempotent(
                        IdempotencyKey::new(RequestId::from_uuid(request_id), command_identity),
                        item_id,
                        expected_queue_revision,
                        expected_item_revision,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not cancel the queue item", error,)
                    })?;
                self.broadcast_queue_change(&change).await;
                Ok(queue_changed_frame(Some(request_id), &change))
            }
            Command::ResumeQueue(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume_queue(request).await
            }
        }
    }

    async fn handle_pair(
        &self,
        request_id: RequestId,
        code: String,
        peer: &PeerIdentity,
    ) -> Result<Frame, Error> {
        if self.security.is_trusted(peer)? {
            return Ok(self.security.pairing_response(request_id, peer));
        }
        let pairing = self
            .security
            .pairing
            .as_ref()
            .ok_or_else(|| master_err!(Pairing, "master pairing is not enabled"))?;
        if !pairing.reserve(&code)? {
            warn!(
                peer = %peer_fingerprint(peer),
                "pairing rejected: code is invalid or expired"
            );
            return Err(master_err!(Pairing, "pairing code is invalid or expired"));
        }
        let reservation = PairingReservation::new(pairing);
        match self.security.trust(peer).await {
            Ok(()) => {
                reservation.commit()?;
                info!(peer = %peer_fingerprint(peer), "peer paired successfully");
                Ok(self.security.pairing_response(request_id, peer))
            }
            Err(error) => {
                warn!(
                    peer = %peer_fingerprint(peer),
                    error = %error.message(),
                    "pairing failed to establish trust"
                );
                Err(error)
            }
        }
    }

    pub(crate) async fn handle_resume(&self, request: ResumeRequest) -> Result<Frame, Error> {
        let page = self
            .service
            .event_page(
                SessionId::from_uuid(request.session_id),
                request.cursor.next_sequence,
                RESUME_PAGE_EVENTS,
            )
            .await
            .map_err(|error| {
                master_err!(Service, "master could not load session event page", error,)
            })?;
        if request.cursor.last_hash != page.cursor_hash().map(|hash| *hash.as_bytes()) {
            return Err(master_err!(
                Protocol,
                "resume cursor does not match the master event page",
            ));
        }

        let mut events = Vec::with_capacity(page.events().len());
        for event in page.events() {
            let wire_event = to_wire_event(event);
            let mut candidate_events = events.clone();
            candidate_events.push(wire_event.clone());
            let candidate = resume_frame(
                request.session_id,
                request.cursor,
                candidate_events,
                page.has_more(),
            );
            match encode_outbound_frame(&self.codec, &candidate) {
                Ok(_) => events.push(wire_event),
                Err(error) if error.kind() == ErrorKind::Resource => {
                    let single_event = resume_frame(
                        request.session_id,
                        request.cursor,
                        vec![wire_event],
                        page.has_more(),
                    );
                    encode_outbound_frame(&self.codec, &single_event)?;
                    break;
                }
                Err(error) => {
                    return Err(master_err!(
                        Codec,
                        "master could not preflight a resume response",
                        error,
                    ));
                }
            }
        }

        let complete = events.len() == page.events().len() && !page.has_more();
        let response = resume_frame(request.session_id, request.cursor, events, complete);
        encode_outbound_frame(&self.codec, &response)?;
        Ok(response)
    }
}
pub(crate) fn resume_frame(
    session_id: id_base::Id,
    base_cursor: Cursor,
    events: Vec<protocol::WireEvent>,
    complete: bool,
) -> Frame {
    let last_hash = events
        .last()
        .map(|event| event.hash)
        .or(base_cursor.last_hash);
    let next_sequence = events
        .last()
        .and_then(|event| event.sequence.checked_add(1))
        .unwrap_or(base_cursor.next_sequence);
    Frame::new(Message::Sync(SyncResponse {
        session_id,
        events,
        cursor: Cursor {
            next_sequence,
            last_hash,
        },
        complete,
    }))
}
#[cfg(test)]
pub(crate) fn validate_resume_cursor(
    events: &[event_log::LogEvent],
    cursor: Cursor,
) -> Result<(), Error> {
    if cursor.next_sequence == 0 {
        return Err(master_err!(
            Protocol,
            "resume cursor sequence must be positive",
        ));
    }

    let expected_next_sequence = events
        .last()
        .map_or(1, |event| event.sequence().saturating_add(1));
    if cursor.next_sequence > expected_next_sequence {
        return Err(master_err!(
            Protocol,
            "resume cursor is ahead of the master event log",
        ));
    }

    let expected_last_hash = if cursor.next_sequence == 1 {
        None
    } else {
        events
            .iter()
            .find(|event| event.sequence().checked_add(1) == Some(cursor.next_sequence))
            .map(|event| *event.hash().as_bytes())
    };
    if cursor.last_hash != expected_last_hash {
        return Err(master_err!(
            Protocol,
            "resume cursor does not match the master event log",
        ));
    }
    Ok(())
}
/// Formats a short, log-safe fingerprint of a peer's public Noise static key.
///
/// The static key is already disclosed to the peer during the handshake, so
/// this is not secret; only a prefix is kept to keep log lines short.
pub(crate) fn peer_fingerprint(peer: &PeerIdentity) -> String {
    peer.as_bytes()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
pub(crate) struct HandlerDrain {
    error: Option<Error>,
    pub(crate) timed_out: bool,
}

pub(crate) async fn drain_handlers(
    handlers: &mut ::tokio::task::JoinSet<Result<(), Error>>,
    shutdown_timeout: Duration,
) -> HandlerDrain {
    let mut first_error = None;
    let drain = async {
        while let Some(result) = handlers.join_next().await {
            if let Err(error) = supervised_handler_result(result)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
    };

    if ::tokio::time::timeout(shutdown_timeout, drain)
        .await
        .is_err()
    {
        // Keep local-execution handlers owned so their cancellation path can
        // drain process groups and remove worktrees. The owner transfers them
        // to its bounded process supervisor after this function returns.
        return HandlerDrain {
            error: first_error
                .or_else(|| Some(master_err!(Lifecycle, "master handler shutdown timed out"))),
            timed_out: true,
        };
    }

    HandlerDrain {
        error: first_error,
        timed_out: false,
    }
}
pub(crate) struct BlockingTaskOwner {
    pub(crate) tasks: Mutex<Vec<::tokio::task::JoinHandle<()>>>,
}

pub(crate) struct OwnedBlockingTasks<'a> {
    owner: &'a BlockingTaskOwner,
    tasks: Option<Vec<::tokio::task::JoinHandle<()>>>,
}

impl Drop for OwnedBlockingTasks<'_> {
    fn drop(&mut self) {
        let Some(tasks) = self.tasks.take() else {
            return;
        };
        if tasks.is_empty() {
            return;
        }
        match self.owner.tasks.lock() {
            Ok(mut owned) => owned.extend(tasks),
            Err(poisoned) => poisoned.into_inner().extend(tasks),
        }
    }
}

impl BlockingTaskOwner {
    pub(crate) fn new() -> Self {
        Self {
            tasks: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn track(&self, task: ::tokio::task::JoinHandle<()>) -> Result<(), Error> {
        match self.tasks.lock() {
            Ok(mut tasks) => {
                tasks.push(task);
                Ok(())
            }
            Err(poisoned) => {
                poisoned.into_inner().push(task);
                Err(master_err!(Lifecycle, "blocking task registry is poisoned"))
            }
        }
    }

    fn has_tasks(&self) -> bool {
        match self.tasks.lock() {
            Ok(tasks) => !tasks.is_empty(),
            Err(poisoned) => !poisoned.into_inner().is_empty(),
        }
    }

    fn take_task(
        &self,
        task_id: ::tokio::task::Id,
    ) -> Result<::tokio::task::JoinHandle<()>, Error> {
        let mut tasks = self
            .tasks
            .lock()
            .map_err(|_poisoned| master_err!(Lifecycle, "blocking task registry is poisoned"))?;
        let index = tasks
            .iter()
            .position(|task| task.id() == task_id)
            .ok_or_else(|| master_err!(Lifecycle, "owned blocking task is missing"))?;
        Ok(tasks.swap_remove(index))
    }

    #[cfg(test)]
    pub(crate) fn task_count(&self) -> usize {
        match self.tasks.lock() {
            Ok(tasks) => tasks.len(),
            Err(poisoned) => poisoned.into_inner().len(),
        }
    }

    fn take(&self) -> (OwnedBlockingTasks<'_>, bool) {
        match self.tasks.lock() {
            Ok(mut tasks) => (
                OwnedBlockingTasks {
                    owner: self,
                    tasks: Some(std::mem::take(&mut *tasks)),
                },
                false,
            ),
            Err(poisoned) => {
                let mut tasks = poisoned.into_inner();
                (
                    OwnedBlockingTasks {
                        owner: self,
                        tasks: Some(std::mem::take(&mut *tasks)),
                    },
                    true,
                )
            }
        }
    }

    pub(crate) async fn drain(&self, timeout: Duration) -> Option<Error> {
        self.drain_until(timeout).await
    }

    pub(crate) async fn drain_until(&self, timeout: Duration) -> Option<Error> {
        let (mut tasks, registry_poisoned) = self.take();
        let mut first_error =
            registry_poisoned.then(|| master_err!(Lifecycle, "blocking task registry is poisoned"));
        let deadline = Instant::now()
            .checked_add(timeout)
            .unwrap_or_else(Instant::now);

        while let Some(owned) = tasks.tasks.as_mut()
            && !owned.is_empty()
        {
            let task = match owned.last_mut() {
                Some(task) => task,
                None => break,
            };
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                for task in owned.iter_mut() {
                    task.abort();
                }
                first_error.get_or_insert_with(|| {
                    master_err!(Lifecycle, "master blocking task drain timed out")
                });
                return first_error;
            };
            let result = ::tokio::time::timeout(remaining, task).await.ok();

            let Some(result) = result else {
                for task in owned.iter_mut() {
                    task.abort();
                }
                first_error.get_or_insert_with(|| {
                    master_err!(Lifecycle, "master blocking task drain timed out")
                });
                return first_error;
            };
            let _completed_task = owned.pop();
            if let Err(error) = result
                && !error.is_cancelled()
                && first_error.is_none()
            {
                first_error = Some(master_err!(Lifecycle, "master blocking task failed", error,));
            }
        }
        tasks.tasks = None;
        first_error
    }
}
pub(crate) struct SecurityState {
    server_config: ServerConfig,
    key_store: Option<Arc<dyn KeyStore>>,
    alias: Option<String>,
    trusted_peers: Mutex<Vec<Vec<u8>>>,
    pairing: Option<PairingCode>,
    enforce_trust: bool,
    pub(crate) task_owner: MasterTaskOwner,
}

impl SecurityState {
    #[cfg(test)]
    pub(crate) fn development() -> Result<Self, Error> {
        Ok(Self {
            server_config: ServerConfig::development().map_err(|error| {
                master_err!(
                    SecureChannel,
                    "failed to create development identity",
                    error,
                )
            })?,
            key_store: None,
            alias: None,
            trusted_peers: Mutex::new(Vec::new()),
            pairing: None,
            enforce_trust: false,
            task_owner: MasterTaskOwner::new(),
        })
    }

    #[cfg(test)]
    fn with_identity(identity: NoiseKeyPair) -> Self {
        Self {
            server_config: ServerConfig::new(identity)
                .expect("master identity must be a valid Noise keypair"),
            key_store: None,
            alias: None,
            trusted_peers: Mutex::new(Vec::new()),
            pairing: None,
            enforce_trust: false,
            task_owner: MasterTaskOwner::new(),
        }
    }

    pub(crate) fn persistent(
        identity: NoiseKeyPair,
        key_store: Arc<dyn KeyStore>,
        alias: String,
        trusted_peers: Vec<Vec<u8>>,
        pairing: Option<PairingCode>,
        task_owner: MasterTaskOwner,
    ) -> Self {
        Self {
            server_config: ServerConfig::new(identity)
                .expect("master identity must be a valid Noise keypair"),
            key_store: Some(key_store),
            alias: Some(alias),
            trusted_peers: Mutex::new(trusted_peers),
            pairing,
            enforce_trust: true,
            task_owner,
        }
    }

    fn is_trusted(&self, peer: &PeerIdentity) -> Result<bool, Error> {
        if !self.enforce_trust {
            return Ok(true);
        }
        Ok(self
            .trusted_peers
            .lock()
            .map_err(|_poison| master_err!(Pairing, "trusted peer lock is poisoned"))?
            .iter()
            .any(|key| key == peer.as_bytes()))
    }

    pub(crate) fn require_trusted(&self, peer: &PeerIdentity) -> Result<(), Error> {
        if self.is_trusted(peer)? {
            Ok(())
        } else {
            Err(master_err!(
                Pairing,
                "device is not paired with this master"
            ))
        }
    }

    pub(crate) async fn trust(&self, peer: &PeerIdentity) -> Result<(), Error> {
        if peer.as_bytes().len() != protocol::NOISE_STATIC_KEY_LENGTH {
            return Err(master_err!(Pairing, "peer identity has an invalid key"));
        }
        if let (Some(key_store), Some(alias)) = (&self.key_store, &self.alias) {
            let key_store = Arc::clone(key_store);
            let alias = alias.clone();
            let static_key = peer.as_bytes().to_vec();
            let (result_sender, result_receiver) = ::tokio::sync::oneshot::channel();
            let task = ::tokio::task::spawn_blocking(move || {
                let result = key_store.trust_peer(&alias, &static_key);
                let _send_result = result_sender.send(result);
            });
            self.task_owner.blocking_tasks().track(task)?;
            result_receiver
                .await
                .map_err(|error| master_err!(Lifecycle, "master trust task failed", error,))?
                .map_err(|error| key_store_error("failed to persist paired device", error))?;
        }
        let mut trusted_peers = self
            .trusted_peers
            .lock()
            .map_err(|_poison| master_err!(Pairing, "trusted peer lock is poisoned"))?;
        if !trusted_peers.iter().any(|key| key == peer.as_bytes()) {
            trusted_peers.push(peer.as_bytes().to_vec());
        }
        Ok(())
    }

    pub(crate) async fn drain_blocking_tasks(&self, timeout: Duration) -> Option<Error> {
        self.task_owner.blocking_tasks.drain(timeout).await
    }

    fn pairing_response(&self, request_id: RequestId, peer: &PeerIdentity) -> Frame {
        Frame::new(Message::Pairing(PairingResponse {
            request_id: request_id.into_uuid(),
            device_static_key: peer.as_bytes().to_vec(),
            master_static_key: self.server_config.static_key().public_key().to_vec(),
        }))
    }
}
