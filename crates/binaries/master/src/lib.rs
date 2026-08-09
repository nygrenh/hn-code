#![forbid(unsafe_code)]

use std::{
    error::Error as StdError,
    fmt,
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use agent::{ChatRequest, ModelProvider};
use agent_openai::{OpenAiConfig, model_provider};
use codec_json::JsonCodec;
use id_base::{RequestId, SessionId};
use key_store::{FileKeyStore, KeyStore};
use master_services::MasterService;
use protocol::{
    Command, Cursor, Frame, Message, PairingResponse, ResumeRequest, SyncResponse, WireError,
    WireErrorCode,
};
use replica::to_wire_event;
use secure_channel::{PeerIdentity, ServerConfig, ServerHandshake, re_exports::NoiseKeyPair};
use session::SessionRepository;
use session_sqlite::SqliteSessionRepository;
use time_base::Timestamp;
use transport_server::{ServerConnection, ServerTransport};

error_base::define_error!(
    Error,
    ErrorKind,
    master_err {
        Startup,
        Transport,
        Codec,
        Service,
        Protocol,
        SecureChannel,
        KeyStore,
        Pairing,
        Lifecycle,
        Model
    }
);

/// Default maximum number of simultaneously handled client connections.
pub const DEFAULT_MAX_CONNECTIONS: usize = 64;

const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_MODEL_TIMEOUT: Duration = Duration::from_secs(30);

/// Resource and deadline limits for a [`MasterEndpoint`].
///
/// The connection limit applies to handshakes and active handlers together:
/// an accepted connection owns one permit until its supervised task exits.
/// Shutdown first stops accepting, then asks handlers to close and waits for
/// them for `shutdown_timeout`. Remaining handlers are aborted when that
/// deadline expires.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MasterConfig {
    max_connections: usize,
    io_timeout: Duration,
    shutdown_timeout: Duration,
    model_timeout: Duration,
}

impl MasterConfig {
    /// Creates a configuration with the default finite I/O and drain limits.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Lifecycle`] when `max_connections` is zero.
    pub fn new(max_connections: usize) -> Result<Self, Error> {
        if max_connections == 0 {
            return Err(master_err!(
                Lifecycle,
                "master connection limit must be positive"
            ));
        }
        Ok(Self {
            max_connections,
            io_timeout: DEFAULT_IO_TIMEOUT,
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
            model_timeout: DEFAULT_MODEL_TIMEOUT,
        })
    }

    /// Sets the finite per-operation transport deadline.
    pub fn with_io_timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() {
            return Err(master_err!(
                Lifecycle,
                "master I/O timeout must be positive"
            ));
        }
        self.io_timeout = timeout;
        Ok(self)
    }

    /// Sets the finite shutdown drain deadline.
    pub fn with_shutdown_timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() {
            return Err(master_err!(
                Lifecycle,
                "master shutdown timeout must be positive"
            ));
        }
        self.shutdown_timeout = timeout;
        Ok(self)
    }

    /// Sets the finite model completion deadline.
    pub fn with_model_timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() {
            return Err(master_err!(
                Lifecycle,
                "master model timeout must be positive"
            ));
        }
        self.model_timeout = timeout;
        Ok(self)
    }

    pub const fn max_connections(self) -> usize {
        self.max_connections
    }

    pub const fn io_timeout(self) -> Duration {
        self.io_timeout
    }

    pub const fn shutdown_timeout(self) -> Duration {
        self.shutdown_timeout
    }

    pub const fn model_timeout(self) -> Duration {
        self.model_timeout
    }
}

impl Default for MasterConfig {
    fn default() -> Self {
        Self {
            max_connections: DEFAULT_MAX_CONNECTIONS,
            io_timeout: DEFAULT_IO_TIMEOUT,
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
            model_timeout: DEFAULT_MODEL_TIMEOUT,
        }
    }
}

pub async fn open_master(
    database_url: &str,
) -> Result<MasterService<SqliteSessionRepository>, Error> {
    let repository = SqliteSessionRepository::connect(database_url)
        .await
        .map_err(|error| {
            master_err!(
                Startup,
                "failed to initialize the session repository",
                error,
            )
        })?;
    Ok(MasterService::new(repository))
}

fn openai_provider_from_env() -> Result<Arc<dyn ModelProvider>, Error> {
    let api_key = std::env::var("TAU_OPENAI_API_KEY")
        .map_err(|error| master_err!(Startup, "TAU_OPENAI_API_KEY is required", error,))?;
    let model = std::env::var("TAU_OPENAI_MODEL")
        .map_err(|error| master_err!(Startup, "TAU_OPENAI_MODEL is required", error,))?;
    let base_url = std::env::var("TAU_OPENAI_BASE_URL").ok();
    let timeout = std::env::var("TAU_OPENAI_TIMEOUT_MS")
        .ok()
        .map(|value| {
            value
                .parse::<u64>()
                .map(Duration::from_millis)
                .map_err(|error| master_err!(Startup, "TAU_OPENAI_TIMEOUT_MS is invalid", error,))
        })
        .transpose()?
        .unwrap_or(DEFAULT_MODEL_TIMEOUT);
    let config = OpenAiConfig::try_new_with_base_url(api_key, model, base_url, timeout)
        .map_err(|error| master_err!(Startup, "invalid OpenAI configuration", error,))?;
    model_provider(config)
        .map_err(|error| master_err!(Startup, "failed to initialize model provider", error,))
}

/// Runs the production master until SIGINT or SIGTERM, then drains owned
/// connection handlers within the configured shutdown deadline.
///
/// The signal watcher is owned and joined by this future. A second signal is
/// ignored while the endpoint drains; the configured drain deadline aborts
/// remaining handlers and reports a lifecycle error.
///
/// # Errors
///
/// Returns startup, signal, accept, handler, or drain errors. Key-store
/// filesystem work is isolated in supervised blocking tasks.
pub async fn run_master(database_url: &str, address: &str) -> Result<(), Error> {
    let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
    let signal_task = ::tokio::spawn(async move {
        let result = wait_for_shutdown_signal().await;
        let _send_result = shutdown_sender.send(());
        result
    });
    let result = run_master_with_shutdown(database_url, address, async move {
        drop(shutdown_receiver.await);
    })
    .await;

    if result.is_err() {
        signal_task.abort();
        let _join_result = signal_task.await;
        return result;
    }

    match signal_task.await {
        Ok(Ok(())) => result,
        Ok(Err(error)) => Err(error),
        Err(error) => Err(master_err!(Lifecycle, "master signal task failed", error,)),
    }
}

async fn run_master_with_shutdown<F>(
    database_url: &str,
    address: &str,
    shutdown: F,
) -> Result<(), Error>
where
    F: Future<Output = ()> + Send,
{
    let service = open_master(database_url).await?;
    let provider = openai_provider_from_env()?;
    let key_store_path = std::env::var("TAU_KEY_STORE").unwrap_or_else(|_| ".tau/keys".to_owned());
    let key_store = Arc::new(FileKeyStore::new(key_store_path));
    let pairing = std::env::var("TAU_PAIRING_CODE")
        .ok()
        .map(|code| PairingCode::new(code, Duration::from_secs(10 * 60)))
        .transpose()?;
    let endpoint =
        MasterEndpoint::with_key_store_async(service, provider, key_store, "master", pairing)
            .await?;
    let server = ServerTransport::bind(address)
        .await
        .map_err(|error| master_err!(Startup, "failed to bind the master transport", error,))?;
    endpoint.serve_with_shutdown(server, shutdown).await
}

async fn wait_for_shutdown_signal() -> Result<(), Error> {
    #[cfg(unix)]
    {
        let mut terminate = ::tokio::signal::unix::signal(
            ::tokio::signal::unix::SignalKind::terminate(),
        )
        .map_err(|error| master_err!(Startup, "failed to install SIGTERM handler", error,))?;
        ::tokio::select! {
            result = ::tokio::signal::ctrl_c() => result
                .map_err(|error| master_err!(Startup, "failed to wait for SIGINT", error,)),
            signal = terminate.recv() => {
                if signal.is_some() {
                    Ok(())
                } else {
                    Err(master_err!(Startup, "SIGTERM stream ended unexpectedly"))
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        ::tokio::signal::ctrl_c()
            .await
            .map_err(|error| master_err!(Startup, "failed to wait for shutdown signal", error,))
    }
}

#[derive(Clone)]
pub struct MasterEndpoint<R> {
    service: MasterService<R>,
    provider: Arc<dyn ModelProvider>,
    codec: JsonCodec,
    security: Arc<SecurityState>,
    config: MasterConfig,
}

impl<R> MasterEndpoint<R> {
    #[cfg(test)]
    pub fn new(service: MasterService<R>, provider: Arc<dyn ModelProvider>) -> Result<Self, Error> {
        Ok(Self {
            service,
            provider,
            codec: JsonCodec::default(),
            security: Arc::new(SecurityState::development()?),
            config: MasterConfig::default(),
        })
    }

    #[cfg(test)]
    pub fn with_identity(
        service: MasterService<R>,
        provider: Arc<dyn ModelProvider>,
        identity: NoiseKeyPair,
    ) -> Self {
        Self {
            service,
            provider,
            codec: JsonCodec::default(),
            security: Arc::new(SecurityState::with_identity(identity)),
            config: MasterConfig::default(),
        }
    }

    /// Applies resource and deadline limits to this endpoint.
    pub fn with_config(mut self, config: MasterConfig) -> Self {
        self.config = config;
        self
    }

    /// Returns the limits used by newly accepted connections.
    pub const fn config(&self) -> MasterConfig {
        self.config
    }

    pub fn with_key_store(
        service: MasterService<R>,
        provider: Arc<dyn ModelProvider>,
        key_store: Arc<dyn KeyStore>,
        alias: impl Into<String>,
        pairing: Option<PairingCode>,
    ) -> Result<Self, Error> {
        let alias = alias.into();
        let identity = key_store
            .load_or_create_identity(&alias)
            .map_err(|error| master_err!(KeyStore, "failed to load master identity", error,))?;
        let trusted_peers = key_store
            .load_trusted_peers(&alias)
            .map_err(|error| master_err!(KeyStore, "failed to load trusted devices", error,))?;
        validate_trusted_peers(&trusted_peers)?;
        Ok(Self::from_persistent_security(
            service,
            provider,
            SecurityState::persistent(identity, key_store, alias, trusted_peers, pairing),
        ))
    }

    /// Loads persistent key material in an owned blocking task before the
    /// endpoint can serve clients.
    ///
    /// # Errors
    ///
    /// Returns a key-store or lifecycle error when loading fails or the
    /// blocking task cannot be joined. Cancellation while loading drops the
    /// caller's wait, but the owned blocking operation may finish its current
    /// filesystem operation before the runtime joins it.
    pub async fn with_key_store_async(
        service: MasterService<R>,
        provider: Arc<dyn ModelProvider>,
        key_store: Arc<dyn KeyStore>,
        alias: impl Into<String>,
        pairing: Option<PairingCode>,
    ) -> Result<Self, Error> {
        let alias = alias.into();
        let loading_store = Arc::clone(&key_store);
        let loading_alias = alias.clone();
        let (identity, trusted_peers) = ::tokio::task::spawn_blocking(move || {
            let identity = loading_store
                .load_or_create_identity(&loading_alias)
                .map_err(|error| master_err!(KeyStore, "failed to load master identity", error,))?;
            let trusted_peers = loading_store
                .load_trusted_peers(&loading_alias)
                .map_err(|error| master_err!(KeyStore, "failed to load trusted devices", error,))?;
            Ok::<_, Error>((identity, trusted_peers))
        })
        .await
        .map_err(|error| master_err!(Lifecycle, "master key-store task failed", error,))??;
        validate_trusted_peers(&trusted_peers)?;

        Ok(Self::from_persistent_security(
            service,
            provider,
            SecurityState::persistent(identity, key_store, alias, trusted_peers, pairing),
        ))
    }

    fn from_persistent_security(
        service: MasterService<R>,
        provider: Arc<dyn ModelProvider>,
        security: SecurityState,
    ) -> Self {
        Self {
            service,
            provider,
            codec: JsonCodec::default(),
            security: Arc::new(security),
            config: MasterConfig::default(),
        }
    }
}

impl<R> MasterEndpoint<R>
where
    R: SessionRepository + Clone + Send + Sync + 'static,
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
    pub async fn serve(self, server: ServerTransport) -> Result<(), Error> {
        self.serve_with_shutdown(server, std::future::pending::<()>())
            .await
    }

    /// Serves clients until `shutdown` resolves, then closes and joins active
    /// handlers within the configured shutdown deadline.
    ///
    /// Cancellation of `shutdown` is observed between transport operations and
    /// while a request is being handled. A request may therefore be dropped
    /// before its service operation commits; callers must use the service's
    /// idempotent request identity when retrying an uncertain command.
    ///
    /// # Errors
    ///
    /// Returns accept, handler, join, or drain errors. A clean peer close and
    /// a clean shutdown are successful outcomes.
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
        let mut handlers = ::tokio::task::JoinSet::new();
        let mut shutdown = std::pin::pin!(shutdown);
        let mut first_error = None;
        let mut accepting = true;

        while accepting {
            ::tokio::select! {
                biased;
                _ = &mut shutdown => {
                    accepting = false;
                }
                joined = handlers.join_next(), if !handlers.is_empty() => {
                    if let Some(result) = joined
                        && let Err(error) = supervised_handler_result(result)
                    {
                        first_error = Some(error);
                        accepting = false;
                    }
                }
                accepted = server.accept_until(operation_deadline(config.io_timeout)),
                    if permits.available_permits() > 0 => {
                    let connection = match accepted {
                        Ok(connection) => connection,
                        Err(error) if error.kind() == transport_server::ErrorKind::Timeout => {
                            continue;
                        }
                        Err(error) => {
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
                    let endpoint = self.clone();
                    let handler_shutdown = shutdown_receiver.clone();
                    handlers.spawn(async move {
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
        let (drain_error, blocking_error) = ::tokio::join!(
            drain_handlers(&mut handlers, config.shutdown_timeout),
            self.security.drain_blocking_tasks(config.shutdown_timeout),
        );
        first_error
            .or(drain_error)
            .or(blocking_error)
            .map_or(Ok(()), Err)
    }

    /// Accepts and serves one client with the configured lifecycle limits.
    ///
    /// The accept and handshake operations are bounded by `io_timeout`.
    /// Dropping this future closes the owned connection; no background task is
    /// retained.
    ///
    /// # Errors
    ///
    /// Returns an accept, handshake, protocol, transport, or service error.
    /// A peer fault applies only to this connection.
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

        loop {
            let bytes = ::tokio::select! {
                result = connection.recv_until(operation_deadline(self.config.io_timeout())) => result.map_err(|error| {
                    master_err!(Transport, "master failed to receive a frame", error,)
                })?,
                _ = shutdown.changed() => break,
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
            let frame: Frame = self
                .codec
                .decode_frame(&plaintext)
                .map_err(|error| master_err!(Codec, "master received invalid JSON", error,))?;
            let request_id = request_id_for_frame(&frame);
            let response = ::tokio::select! {
                response = self.handle(frame, channel.peer_identity()) => response,
                _ = shutdown.changed() => break,
            };
            let response = match response {
                Ok(response) => response,
                Err(error) => Frame::new(Message::Error {
                    request_id,
                    error: wire_error(&error),
                }),
            };
            let plaintext = self
                .codec
                .encode(&response)
                .map_err(|error| master_err!(Codec, "master failed to encode response", error,))?;
            let bytes = channel.encrypt(&plaintext).map_err(|error| {
                master_err!(SecureChannel, "master failed to encrypt response", error,)
            })?;
            ::tokio::select! {
                result = connection.send_until(
                    bytes.into(),
                    operation_deadline(self.config.io_timeout()),
                ) => result
                    .map_err(|error| {
                        master_err!(Transport, "master failed to send a response", error,)
                    })?,
                _ = shutdown.changed() => return Ok(()),
            }
        }
        ::tokio::select! {
            result = connection.close_until(operation_deadline(self.config.io_timeout())) => result
                .map_err(|error| master_err!(Transport, "master failed to close a client", error,)),
            _ = shutdown.changed() => Ok(()),
        }
    }

    async fn handle(&self, frame: Frame, peer: &PeerIdentity) -> Result<Frame, Error> {
        frame
            .validate()
            .map_err(|error| master_err!(Protocol, "master rejected protocol frame", error,))?;
        match frame.message {
            Message::Command(command) => self.handle_command(command, peer).await,
            Message::Resume(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume(request).await
            }
            Message::Event(_)
            | Message::Pairing(_)
            | Message::ChatResponse(_)
            | Message::Sync(_)
            | Message::Error { .. } => {
                Err(master_err!(Protocol, "message is not a client request"))
            }
        }
    }

    async fn handle_command(&self, command: Command, peer: &PeerIdentity) -> Result<Frame, Error> {
        match command {
            Command::Pair { request_id, code } => {
                self.handle_pair(RequestId::from_uuid(request_id), code, peer)
                    .await
            }
            Command::AppendMessage {
                request_id,
                session_id,
                content,
            } => {
                self.security.require_trusted(peer)?;
                // The durable user event is idempotent. Model output is not
                // persisted, so a replay deliberately recompletes the model
                // and returns the same committed event with fresh output.
                let outcome = self
                    .service
                    .append_message_command(
                        SessionId::from_uuid(session_id),
                        RequestId::from_uuid(request_id),
                        Command::AppendMessage {
                            request_id,
                            session_id,
                            content: content.clone(),
                        }
                        .identity(),
                        Timestamp::now_utc(),
                        content.clone(),
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not append a message", error,)
                    })?;
                let request = ChatRequest::try_new(RequestId::from_uuid(request_id), content)
                    .map_err(|error| master_err!(Model, "model request is invalid", error,))?;
                let completion = ::tokio::time::timeout(
                    self.config.model_timeout(),
                    self.provider.complete(request),
                )
                .await
                .map_err(|error| master_err!(Model, "model completion timed out", error,))?
                .map_err(|error| master_err!(Model, "model provider failed", error,))?;
                Ok(Frame::new(Message::ChatResponse(protocol::ChatResponse {
                    request_id,
                    session_id,
                    user_event: to_wire_event(outcome.event()),
                    content: completion.into_content(),
                })))
            }
            Command::CreateCheckpoint {
                request_id,
                session_id,
                label,
            } => {
                self.security.require_trusted(peer)?;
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
                Ok(Frame::new(Message::Event(to_wire_event(outcome.event()))))
            }
            Command::CompleteSession {
                request_id,
                session_id,
            } => {
                self.security.require_trusted(peer)?;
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
                Ok(Frame::new(Message::Event(to_wire_event(outcome.event()))))
            }
            Command::Resume(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume(request).await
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
            return Err(master_err!(Pairing, "pairing code is invalid or expired"));
        }
        match self.security.trust(peer).await {
            Ok(()) => {
                pairing.commit()?;
                Ok(self.security.pairing_response(request_id, peer))
            }
            Err(error) => {
                pairing.release()?;
                Err(error)
            }
        }
    }

    async fn handle_resume(&self, request: ResumeRequest) -> Result<Frame, Error> {
        let events = self
            .service
            .events(SessionId::from_uuid(request.session_id))
            .await
            .map_err(
                |error| master_err!(Service, "master could not load session events", error,),
            )?;
        validate_resume_cursor(&events, request.cursor)?;
        let events: Vec<_> = events
            .into_iter()
            .filter(|event| event.sequence() >= request.cursor.next_sequence)
            .map(|event| to_wire_event(&event))
            .collect();
        let last_hash = events
            .last()
            .map(|event| event.hash)
            .or(request.cursor.last_hash);
        let next_sequence = events
            .last()
            .and_then(|event| event.sequence.checked_add(1))
            .unwrap_or(request.cursor.next_sequence);
        Ok(Frame::new(Message::Sync(SyncResponse {
            session_id: request.session_id,
            events,
            cursor: Cursor {
                next_sequence,
                last_hash,
            },
            complete: true,
        })))
    }
}

fn validate_resume_cursor(events: &[event_log::LogEvent], cursor: Cursor) -> Result<(), Error> {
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

fn operation_deadline(timeout: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(timeout).unwrap_or(now)
}

fn request_id_for_frame(frame: &Frame) -> Option<id_base::Id> {
    match &frame.message {
        Message::Command(command) => Some(match command {
            Command::Pair { request_id, .. }
            | Command::AppendMessage { request_id, .. }
            | Command::CreateCheckpoint { request_id, .. }
            | Command::CompleteSession { request_id, .. } => *request_id,
            Command::Resume(request) => request.request_id,
        }),
        Message::Resume(request) => Some(request.request_id),
        _ => None,
    }
}

fn wire_error(error: &Error) -> WireError {
    match error.kind() {
        ErrorKind::Protocol => protocol_wire_error(error),
        ErrorKind::Pairing => WireError::new(WireErrorCode::PairingRequired, "pairing is required"),
        ErrorKind::Model => WireError::new(WireErrorCode::Internal, "model request failed"),
        ErrorKind::Service => service_wire_error(error),
        ErrorKind::Transport
        | ErrorKind::Codec
        | ErrorKind::SecureChannel
        | ErrorKind::KeyStore
        | ErrorKind::Startup
        | ErrorKind::Lifecycle => WireError::new(WireErrorCode::Internal, "internal server error"),
    }
}

fn protocol_wire_error(error: &Error) -> WireError {
    let Some(source) = StdError::source(error) else {
        return WireError::new(WireErrorCode::InvalidRequest, "request is invalid");
    };
    let Some(protocol_error) = source.downcast_ref::<protocol::Error>() else {
        return WireError::new(WireErrorCode::InvalidRequest, "request is invalid");
    };
    match protocol_error.kind() {
        protocol::ErrorKind::InvalidTimestamp => {
            WireError::new(WireErrorCode::InvalidEvent, "event timestamp is invalid")
        }
        protocol::ErrorKind::InvalidChatResponse => {
            WireError::new(WireErrorCode::InvalidRequest, "chat response is invalid")
        }
        protocol::ErrorKind::InvalidCorrelation => WireError::new(
            WireErrorCode::InvalidRequest,
            "request correlation is invalid",
        ),
        protocol::ErrorKind::InvalidPairingCode | protocol::ErrorKind::InvalidPairingCredential => {
            WireError::new(WireErrorCode::InvalidRequest, "pairing data is invalid")
        }
        protocol::ErrorKind::UnsupportedVersion { .. } => WireError::new(
            WireErrorCode::UnsupportedVersion,
            "protocol version is unsupported",
        ),
    }
}

fn service_wire_error(error: &Error) -> WireError {
    let Some(source) = StdError::source(error) else {
        return WireError::new(WireErrorCode::Internal, "request could not be completed");
    };
    let Some(service_error) = source.downcast_ref::<master_services::Error>() else {
        return WireError::new(WireErrorCode::Internal, "request could not be completed");
    };
    match service_error.kind() {
        master_services::ErrorKind::InvalidRequest => {
            WireError::new(WireErrorCode::NotFound, "session was not found")
        }
        master_services::ErrorKind::Repository => {
            WireError::new(WireErrorCode::Internal, "request could not be completed")
        }
    }
}

fn supervised_handler_result(
    result: Result<Result<(), Error>, ::tokio::task::JoinError>,
) -> Result<(), Error> {
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) if is_expected_peer_fault(&error) => Ok(()),
        Ok(Err(error)) => Err(error),
        Err(error) => Err(master_err!(
            Lifecycle,
            "master connection handler task failed",
            error,
        )),
    }
}

fn is_expected_peer_fault(error: &Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Transport | ErrorKind::Codec | ErrorKind::Protocol | ErrorKind::SecureChannel
    )
}

async fn drain_handlers(
    handlers: &mut ::tokio::task::JoinSet<Result<(), Error>>,
    shutdown_timeout: Duration,
) -> Option<Error> {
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
        handlers.abort_all();
        while let Some(result) = handlers.join_next().await {
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
                Err(error) if !error.is_cancelled() => {
                    if first_error.is_none() {
                        first_error = Some(master_err!(
                            Lifecycle,
                            "master connection handler task failed",
                            error,
                        ));
                    }
                }
                Err(_) => {}
            }
        }
        return first_error
            .or_else(|| Some(master_err!(Lifecycle, "master handler shutdown timed out")));
    }

    first_error
}

pub fn startup_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    master_err!(Startup, "failed to start or initialize the master", error)
}

fn validate_trusted_peers(peers: &[Vec<u8>]) -> Result<(), Error> {
    for (index, peer) in peers.iter().enumerate() {
        if peer.len() != protocol::NOISE_STATIC_KEY_LENGTH {
            return Err(master_err!(
                KeyStore,
                format!("trusted device {index} has an invalid key")
            ));
        }
        if peers.iter().take(index).any(|known| known == peer) {
            return Err(master_err!(
                KeyStore,
                "trusted devices contain a duplicate key"
            ));
        }
    }
    Ok(())
}

const PAIRING_CODE_MAX_LIFETIME: Duration = Duration::from_secs(15 * 60);
const PAIRING_CODE_MAX_FAILED_ATTEMPTS: u8 = 5;
const PAIRING_CODE_LOCKOUT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct PairingCode {
    state: Arc<Mutex<PairingCodeState>>,
}

impl fmt::Debug for PairingCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingCode")
            .field("configured", &true)
            .field("secret", &"<redacted>")
            .finish()
    }
}

struct PairingCodeState {
    code: String,
    expires_at: Instant,
    consumed: bool,
    reserved: bool,
    failed_attempts: u8,
    locked_until: Option<Instant>,
}

impl PairingCode {
    /// Creates a bounded, expiring, single-use pairing secret.
    ///
    /// The code must be 32 random bytes encoded as 64 hexadecimal characters;
    /// `lifetime` may not exceed fifteen minutes. Failed guesses are globally
    /// locked out after five attempts.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Pairing`] for a malformed code, an empty or
    /// overlong lifetime, or an overflow while calculating the expiry.
    pub fn new(code: impl Into<String>, lifetime: Duration) -> Result<Self, Error> {
        let code = code.into();
        if !is_valid_pairing_code(&code) {
            return Err(master_err!(
                Pairing,
                "pairing code must contain 64 hexadecimal characters"
            ));
        }
        if lifetime.is_zero() || lifetime > PAIRING_CODE_MAX_LIFETIME {
            return Err(master_err!(
                Pairing,
                "pairing code lifetime is outside the allowed range"
            ));
        }
        Ok(Self {
            state: Arc::new(Mutex::new(PairingCodeState {
                code,
                expires_at: Instant::now()
                    .checked_add(lifetime)
                    .ok_or_else(|| master_err!(Pairing, "pairing code lifetime is too large"))?,
                consumed: false,
                reserved: false,
                failed_attempts: 0,
                locked_until: None,
            })),
        })
    }

    fn reserve(&self, candidate: &str) -> Result<bool, Error> {
        let mut state = self
            .state
            .lock()
            .map_err(|_poison| master_err!(Pairing, "pairing state lock is poisoned"))?;
        let now = Instant::now();
        if state.consumed
            || state.reserved
            || now >= state.expires_at
            || state.locked_until.is_some_and(|until| now < until)
        {
            return Ok(false);
        }
        if !constant_time_equal(state.code.as_bytes(), candidate.as_bytes()) {
            state.failed_attempts = state.failed_attempts.saturating_add(1);
            if state.failed_attempts >= PAIRING_CODE_MAX_FAILED_ATTEMPTS {
                state.locked_until = now.checked_add(PAIRING_CODE_LOCKOUT);
            }
            return Ok(false);
        }
        state.reserved = true;
        Ok(true)
    }

    fn commit(&self) -> Result<(), Error> {
        let mut state = self
            .state
            .lock()
            .map_err(|_poison| master_err!(Pairing, "pairing state lock is poisoned"))?;
        if state.consumed || !state.reserved {
            return Err(master_err!(Pairing, "pairing code is no longer usable"));
        }
        state.reserved = false;
        state.consumed = true;
        Ok(())
    }

    fn release(&self) -> Result<(), Error> {
        let mut state = self
            .state
            .lock()
            .map_err(|_poison| master_err!(Pairing, "pairing state lock is poisoned"))?;
        state.reserved = false;
        Ok(())
    }
}

fn is_valid_pairing_code(code: &str) -> bool {
    code.len() == protocol::PAIRING_CODE_LENGTH
        && code
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f' | b'A'..=b'F'))
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        difference |= usize::from(left.get(index).copied().unwrap_or_default())
            ^ usize::from(right.get(index).copied().unwrap_or_default());
    }
    difference == 0
}

struct BlockingTaskOwner {
    tasks: Mutex<Vec<::tokio::task::JoinHandle<()>>>,
}

impl BlockingTaskOwner {
    fn new() -> Self {
        Self {
            tasks: Mutex::new(Vec::new()),
        }
    }

    fn track(
        &self,
        task: ::tokio::task::JoinHandle<()>,
    ) -> Result<(), (Error, ::tokio::task::JoinHandle<()>)> {
        match self.tasks.lock() {
            Ok(mut tasks) => {
                tasks.push(task);
                Ok(())
            }
            Err(_poison) => Err((
                master_err!(Lifecycle, "blocking task registry is poisoned"),
                task,
            )),
        }
    }

    async fn drain(&self, timeout: Duration) -> Option<Error> {
        let mut tasks = match self.tasks.lock() {
            Ok(mut tasks) => std::mem::take(&mut *tasks),
            Err(_poison) => {
                return Some(master_err!(Lifecycle, "blocking task registry is poisoned"));
            }
        };
        let drain = async {
            while let Some(task) = tasks.pop() {
                if let Err(error) = task.await
                    && !error.is_cancelled()
                {
                    return Some(master_err!(Lifecycle, "master blocking task failed", error,));
                }
            }
            None
        };
        if ::tokio::time::timeout(timeout, drain).await.is_err() {
            for task in tasks {
                task.abort();
            }
            return Some(master_err!(
                Lifecycle,
                "master blocking task drain timed out"
            ));
        }
        None
    }
}

struct SecurityState {
    server_config: ServerConfig,
    key_store: Option<Arc<dyn KeyStore>>,
    alias: Option<String>,
    trusted_peers: Mutex<Vec<Vec<u8>>>,
    pairing: Option<PairingCode>,
    enforce_trust: bool,
    blocking_tasks: Arc<BlockingTaskOwner>,
}

impl SecurityState {
    #[cfg(test)]
    fn development() -> Result<Self, Error> {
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
            blocking_tasks: Arc::new(BlockingTaskOwner::new()),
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
            blocking_tasks: Arc::new(BlockingTaskOwner::new()),
        }
    }

    fn persistent(
        identity: NoiseKeyPair,
        key_store: Arc<dyn KeyStore>,
        alias: String,
        trusted_peers: Vec<Vec<u8>>,
        pairing: Option<PairingCode>,
    ) -> Self {
        Self {
            server_config: ServerConfig::new(identity)
                .expect("master identity must be a valid Noise keypair"),
            key_store: Some(key_store),
            alias: Some(alias),
            trusted_peers: Mutex::new(trusted_peers),
            pairing,
            enforce_trust: true,
            blocking_tasks: Arc::new(BlockingTaskOwner::new()),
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

    fn require_trusted(&self, peer: &PeerIdentity) -> Result<(), Error> {
        if self.is_trusted(peer)? {
            Ok(())
        } else {
            Err(master_err!(
                Pairing,
                "device is not paired with this master"
            ))
        }
    }

    async fn trust(&self, peer: &PeerIdentity) -> Result<(), Error> {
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
            if let Err((error, task)) = self.blocking_tasks.track(task) {
                task.abort();
                return Err(error);
            }
            result_receiver
                .await
                .map_err(|error| master_err!(Lifecycle, "master trust task failed", error,))?
                .map_err(
                    |error| master_err!(KeyStore, "failed to persist paired device", error,),
                )?;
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

    async fn drain_blocking_tasks(&self, timeout: Duration) -> Option<Error> {
        self.blocking_tasks.drain(timeout).await
    }

    fn pairing_response(&self, request_id: RequestId, peer: &PeerIdentity) -> Frame {
        Frame::new(Message::Pairing(PairingResponse {
            request_id: request_id.into_uuid(),
            device_static_key: peer.as_bytes().to_vec(),
            master_static_key: self.server_config.static_key().public_key().to_vec(),
        }))
    }
}

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
fn error_frame_for_test(frame: &Frame, error: &Error) -> Frame {
    Frame::new(Message::Error {
        request_id: request_id_for_frame(frame),
        error: wire_error(error),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent::ChatResponse as AgentChatResponse;
    use client_core::Client;
    use domain::ProjectId;
    use id_base::{EventId, RequestId, SessionId};
    use replica_sqlite::SqliteReplicaStore;
    use secure_channel::{ClientConfig, ClientHandshake, ServerConfig, ServerHandshake};
    use std::{
        future::Future,
        pin::Pin,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        task::{Context, Poll},
    };
    use transport_client::ClientTransport;

    #[derive(Clone)]
    struct RecordingProvider {
        calls: Arc<Mutex<Vec<(RequestId, String)>>>,
        result: ProviderResult,
    }

    #[derive(Clone)]
    enum ProviderResult {
        Success(String),
        Failure {
            kind: agent::ErrorKind,
            message: String,
        },
    }

    impl ModelProvider for RecordingProvider {
        fn complete<'a>(
            &'a self,
            request: ChatRequest,
        ) -> agent::re_exports::BoxFuture<'a, Result<AgentChatResponse, agent::Error>> {
            self.calls
                .lock()
                .expect("recording provider lock is not poisoned")
                .push((request.request_id(), request.content().to_owned()));
            let result = self.result.clone();
            Box::pin(async move {
                match result {
                    ProviderResult::Success(content) => AgentChatResponse::try_new(content),
                    ProviderResult::Failure { kind, message } => {
                        Err(agent::Error::new(kind, message))
                    }
                }
            })
        }
    }

    struct PendingProvider {
        state: Arc<PendingState>,
    }

    struct PendingState {
        started: ::tokio::sync::Notify,
        dropped: AtomicBool,
    }

    struct PendingCompletion {
        state: Arc<PendingState>,
    }

    impl Future for PendingCompletion {
        type Output = Result<AgentChatResponse, agent::Error>;

        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
            Poll::Pending
        }
    }

    impl Drop for PendingCompletion {
        fn drop(&mut self) {
            self.state.dropped.store(true, Ordering::SeqCst);
        }
    }

    impl ModelProvider for PendingProvider {
        fn complete<'a>(
            &'a self,
            _: ChatRequest,
        ) -> agent::re_exports::BoxFuture<'a, Result<AgentChatResponse, agent::Error>> {
            self.state.started.notify_one();
            Box::pin(PendingCompletion {
                state: Arc::clone(&self.state),
            })
        }
    }

    async fn connect_test_client(
        address: std::net::SocketAddr,
    ) -> (ClientTransport, secure_channel::SecureChannel, JsonCodec) {
        let mut transport = ClientTransport::connect(&format!("ws://{address}"))
            .await
            .unwrap();
        let mut handshake = ClientHandshake::new(ClientConfig::development().unwrap()).unwrap();
        transport
            .send(handshake.start().unwrap().into())
            .await
            .unwrap();
        let handshake_response = transport.recv().await.unwrap().unwrap();
        let final_handshake = handshake.receive(&handshake_response).unwrap().unwrap();
        transport.send(final_handshake.into()).await.unwrap();
        (transport, handshake.finish().unwrap(), JsonCodec::default())
    }

    async fn roundtrip(
        transport: &mut ClientTransport,
        channel: &mut secure_channel::SecureChannel,
        codec: &JsonCodec,
        frame: &Frame,
    ) -> Frame {
        transport
            .send(
                channel
                    .encrypt(&codec.encode(frame).unwrap())
                    .unwrap()
                    .into(),
            )
            .await
            .unwrap();
        codec
            .decode_frame(
                &channel
                    .decrypt(&transport.recv().await.unwrap().unwrap())
                    .unwrap(),
            )
            .unwrap()
    }

    async fn connect_test_client_until(
        address: std::net::SocketAddr,
        deadline: Instant,
    ) -> (ClientTransport, secure_channel::SecureChannel, JsonCodec) {
        let mut transport = ClientTransport::connect_until(&format!("ws://{address}"), deadline)
            .await
            .unwrap();
        let mut handshake = ClientHandshake::new(ClientConfig::development().unwrap()).unwrap();
        transport
            .send_until(handshake.start().unwrap().into(), deadline)
            .await
            .unwrap();
        let handshake_response = transport.recv_until(deadline).await.unwrap().unwrap();
        let final_handshake = handshake.receive(&handshake_response).unwrap().unwrap();
        transport
            .send_until(final_handshake.into(), deadline)
            .await
            .unwrap();
        (transport, handshake.finish().unwrap(), JsonCodec::default())
    }

    async fn roundtrip_until(
        transport: &mut ClientTransport,
        channel: &mut secure_channel::SecureChannel,
        codec: &JsonCodec,
        frame: &Frame,
        deadline: Instant,
    ) -> Frame {
        transport
            .send_until(
                channel
                    .encrypt(&codec.encode(frame).unwrap())
                    .unwrap()
                    .into(),
                deadline,
            )
            .await
            .unwrap();
        codec
            .decode_frame(
                &channel
                    .decrypt(&transport.recv_until(deadline).await.unwrap().unwrap())
                    .unwrap(),
            )
            .unwrap()
    }

    fn append_frame(request_id: RequestId, session_id: SessionId, content: &str) -> Frame {
        Frame::new(Message::Command(Command::AppendMessage {
            request_id: request_id.into_uuid(),
            session_id: session_id.into_uuid(),
            content: content.to_owned(),
        }))
    }

    #[test]
    fn rejects_resume_cursors_that_do_not_match_the_log() {
        let session_id = SessionId::new();
        let mut log = event_log::EventLog::new(session_id);
        log.append(
            EventId::new(),
            Timestamp::from_unix_timestamp(1).unwrap(),
            event_log::EventPayload::SessionStarted,
        )
        .unwrap();
        let events = log.events();

        let error = validate_resume_cursor(
            events,
            Cursor {
                next_sequence: 2,
                last_hash: None,
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Protocol);
    }

    #[test]
    fn pairing_code_is_single_use_and_requires_commit() {
        let code = "a1".repeat(protocol::PAIRING_CODE_LENGTH / 2);
        let pairing = PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap();
        assert!(
            !pairing
                .reserve(&"0".repeat(protocol::PAIRING_CODE_LENGTH))
                .unwrap()
        );
        assert!(pairing.reserve(&code).unwrap());
        assert!(!pairing.reserve(&code).unwrap());
        pairing.release().unwrap();
        assert!(pairing.reserve(&code).unwrap());
        pairing.commit().unwrap();
        assert!(!pairing.reserve(&code).unwrap());
    }

    #[test]
    fn pairing_code_rejects_weak_or_long_lived_configuration() {
        assert!(PairingCode::new("123456", Duration::from_secs(60)).is_err());
        assert!(
            PairingCode::new(
                "a1".repeat(protocol::PAIRING_CODE_LENGTH / 2),
                PAIRING_CODE_MAX_LIFETIME + Duration::from_secs(1),
            )
            .is_err()
        );
    }

    #[test]
    fn pairing_code_locks_after_failed_attempts_and_expires() {
        let code = "b2".repeat(protocol::PAIRING_CODE_LENGTH / 2);
        let pairing = PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap();
        let wrong = "c3".repeat(protocol::PAIRING_CODE_LENGTH / 2);
        for _ in 0..PAIRING_CODE_MAX_FAILED_ATTEMPTS {
            assert!(!pairing.reserve(&wrong).unwrap());
        }
        assert!(!pairing.reserve(&code).unwrap());

        let expiring = PairingCode::new(code.clone(), Duration::from_millis(1)).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert!(!expiring.reserve(&code).unwrap());
    }

    #[test]
    fn pairing_code_debug_redacts_the_secret() {
        let code = "d4".repeat(protocol::PAIRING_CODE_LENGTH / 2);
        let debug = format!(
            "{:?}",
            PairingCode::new(code.clone(), Duration::from_secs(60)).unwrap()
        );
        assert!(debug.contains("PairingCode"));
        assert!(debug.contains("redacted"));
        assert!(!debug.contains(&code));
    }

    #[::tokio::test]
    async fn persistent_security_rejects_unknown_peers_until_pairing_commits() {
        let server_config = ServerConfig::development().unwrap();
        let client_config = ClientConfig::development().unwrap();
        let mut client_handshake = ClientHandshake::new(client_config).unwrap();
        let mut server_handshake = ServerHandshake::new(server_config).unwrap();
        let first = client_handshake.start().unwrap();
        let second = server_handshake.receive(&first).unwrap().unwrap();
        let third = client_handshake.receive(&second).unwrap().unwrap();
        assert!(server_handshake.receive(&third).unwrap().is_none());
        let peer = client_handshake.finish().unwrap().peer_identity().clone();

        let root =
            std::env::temp_dir().join(format!("tau-master-security-{}", id_base::Uuid::new_v4()));
        let key_store: Arc<dyn KeyStore> = Arc::new(FileKeyStore::new(&root));
        let identity = ServerConfig::development().unwrap().static_key().clone();
        let security =
            SecurityState::persistent(identity, key_store, "master".to_owned(), vec![], None);

        assert_eq!(
            security.require_trusted(&peer).unwrap_err().kind(),
            ErrorKind::Pairing
        );
        security.trust(&peer).await.unwrap();
        assert!(security.require_trusted(&peer).is_ok());
        drop(std::fs::remove_dir_all(root));
    }

    #[::tokio::test]
    async fn persistent_key_store_load_runs_off_executor_workers() {
        #[derive(Clone)]
        struct DelayedKeyStore {
            identity: NoiseKeyPair,
            delay: Duration,
        }

        impl KeyStore for DelayedKeyStore {
            fn load_identity(&self, _: &str) -> Result<Option<NoiseKeyPair>, key_store::Error> {
                std::thread::sleep(self.delay);
                Ok(Some(self.identity.clone()))
            }

            fn save_identity(&self, _: &str, _: &NoiseKeyPair) -> Result<(), key_store::Error> {
                Ok(())
            }

            fn load_device_credential(
                &self,
                _: &str,
            ) -> Result<Option<key_store::DeviceCredential>, key_store::Error> {
                Ok(None)
            }

            fn save_device_credential(
                &self,
                _: &str,
                _: &key_store::DeviceCredential,
            ) -> Result<(), key_store::Error> {
                Ok(())
            }

            fn load_trusted_peers(&self, _: &str) -> Result<Vec<Vec<u8>>, key_store::Error> {
                std::thread::sleep(self.delay);
                Ok(Vec::new())
            }

            fn trust_peer(&self, _: &str, _: &[u8]) -> Result<(), key_store::Error> {
                Ok(())
            }
        }

        let service = open_master("sqlite::memory:").await.unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let identity = ServerConfig::development().unwrap().static_key().clone();
        let store = Arc::new(DelayedKeyStore {
            identity,
            delay: Duration::from_millis(100),
        });
        let mut endpoint = Box::pin(MasterEndpoint::with_key_store_async(
            service,
            Arc::new(provider),
            store,
            "master",
            None,
        ));
        ::tokio::select! {
            _result = &mut endpoint => panic!("key-store load unexpectedly completed early"),
            _ = ::tokio::time::sleep(Duration::from_millis(20)) => {}
        }
        endpoint.await.unwrap();
    }

    #[test]
    fn wire_errors_are_safe_and_keep_command_correlation() {
        let request_id = id_base::Id::new_v4();
        let frame = Frame::new(Message::Command(Command::CompleteSession {
            request_id,
            session_id: id_base::Id::new_v4(),
        }));
        let error = master_err!(Model, "provider secret must not escape");
        let response = error_frame_for_test(&frame, &error);
        let Message::Error {
            request_id: response_id,
            error,
        } = response.message
        else {
            panic!("expected wire error");
        };
        assert_eq!(response_id, Some(request_id));
        assert_eq!(error.code, WireErrorCode::Internal);
        assert_eq!(error.message, "model request failed");
        assert!(!error.message.contains("secret"));
    }

    #[test]
    fn service_and_protocol_errors_keep_semantic_wire_categories() {
        let service_error = master_services::Error::new(
            master_services::ErrorKind::InvalidRequest,
            "private session diagnostic",
        );
        let service_error = master_err!(Service, "service operation failed", service_error,);
        let wire = wire_error(&service_error);
        assert_eq!(wire.code, WireErrorCode::NotFound);
        assert_eq!(wire.message, "session was not found");

        let protocol_error = protocol::Error::new(
            protocol::ErrorKind::UnsupportedVersion { version: 99 },
            "private version diagnostic",
        );
        let protocol_error = master_err!(Protocol, "protocol operation failed", protocol_error,);
        let wire = wire_error(&protocol_error);
        assert_eq!(wire.code, WireErrorCode::UnsupportedVersion);
        assert_eq!(wire.message, "protocol version is unsupported");
    }

    #[::tokio::test]
    async fn loopback_append_correlates_exact_request_and_committed_event() {
        let session_id = SessionId::new();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("world".to_owned()),
        };

        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let (mut transport, mut channel, codec) = connect_test_client(address).await;

        let response = roundtrip(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hello"),
        )
        .await;
        let Message::ChatResponse(response) = response.message else {
            panic!("expected chat response");
        };
        assert_eq!(response.request_id, request_id.into_uuid());
        assert_eq!(response.session_id, session_id.into_uuid());
        assert_eq!(response.content, "world");
        let events = verification_service.events(session_id).await.unwrap();
        assert_eq!(events.len(), 2);
        let [_, user_event] = events.as_slice() else {
            panic!("session has exactly two events");
        };
        assert!(matches!(
            user_event.payload(),
            event_log::EventPayload::Message { content } if content == "hello"
        ));
        assert_eq!(response.user_event, to_wire_event(user_event));
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            &[(request_id, String::from("hello"))]
        );

        transport.close().await.unwrap();
        server_task.await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn stage5_loopback_client_replica_proves_committed_user_event() {
        let session_id = SessionId::new();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new();
        let content = "stage 5 message";
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("stage 5 model response".to_owned()),
        };
        let replica_store = SqliteReplicaStore::connect("sqlite::memory:")
            .await
            .unwrap();
        let mut client = Client::load(replica_store.clone(), session_id)
            .await
            .unwrap();

        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let deadline = Instant::now() + Duration::from_secs(5);
        let (mut transport, mut channel, codec) =
            connect_test_client_until(address, deadline).await;

        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &client.resume_frame(RequestId::new()),
            deadline,
        )
        .await;
        let Message::Sync(sync) = response.message else {
            panic!("expected session resume response");
        };
        assert_eq!(client.apply_sync(sync).await.unwrap(), 1);
        assert_eq!(client.snapshot().event_count(), 1);

        let response = roundtrip_until(
            &mut transport,
            &mut channel,
            &codec,
            &client.append_message_command(request_id, content),
            deadline,
        )
        .await;
        let Message::ChatResponse(response) = response.message else {
            panic!("expected chat response");
        };
        assert_eq!(RequestId::from(response.request_id), request_id);
        assert_eq!(SessionId::from(response.session_id), session_id);
        assert_eq!(response.content, "stage 5 model response");
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            &[(request_id, content.to_owned())]
        );

        let server_events = verification_service.events(session_id).await.unwrap();
        assert_eq!(server_events.len(), 2);
        let [start_event, user_event] = server_events.as_slice() else {
            panic!("session has exactly two events");
        };
        assert!(matches!(
            start_event.payload(),
            event_log::EventPayload::SessionStarted
        ));
        assert!(matches!(
            user_event.payload(),
            event_log::EventPayload::Message { content: event_content }
                if event_content == content
        ));
        assert_eq!(response.user_event, to_wire_event(user_event));
        assert_eq!(
            client
                .apply_received_event(response.user_event)
                .await
                .unwrap(),
            client_core::ApplyResult::Applied
        );
        assert_eq!(client.snapshot().event_count(), 2);

        let replica_events = replica_store.load_events(session_id).await.unwrap();
        assert_eq!(replica_events, server_events);
        assert_eq!(replica_events.len(), 2);
        let [replica_start_event, replica_user_event] = replica_events.as_slice() else {
            panic!("replica has exactly two events");
        };
        assert!(matches!(
            replica_start_event.payload(),
            event_log::EventPayload::SessionStarted
        ));
        assert!(matches!(
            replica_user_event.payload(),
            event_log::EventPayload::Message { content: event_content }
                if event_content == content
        ));

        transport.close_until(deadline).await.unwrap();
        ::tokio::time::timeout(Duration::from_secs(1), server_task)
            .await
            .expect("server should finish after client close")
            .unwrap()
            .unwrap();
    }

    #[::tokio::test]
    async fn loopback_provider_failure_is_safe_and_user_event_is_durable() {
        let session_id = SessionId::new();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Failure {
                kind: agent::ErrorKind::RequestFailed,
                message: "provider secret sentinel".to_owned(),
            },
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let (mut transport, mut channel, codec) = connect_test_client(address).await;

        let response = roundtrip(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hello"),
        )
        .await;
        let Message::Error {
            request_id: response_id,
            error,
        } = response.message
        else {
            panic!("expected provider error");
        };
        assert_eq!(response_id, Some(request_id.into_uuid()));
        assert_eq!(error.code, WireErrorCode::Internal);
        assert_eq!(error.message, "model request failed");
        assert!(!error.message.contains("sentinel"));
        assert_eq!(
            verification_service.events(session_id).await.unwrap().len(),
            2
        );

        transport.close().await.unwrap();
        server_task.await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn same_request_replay_reuses_event_but_recompletes_model() {
        let session_id = SessionId::new();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new(), Timestamp::now_utc())
            .await
            .unwrap();
        let verification_service = service.clone();
        let request_id = RequestId::new();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingProvider {
            calls: Arc::clone(&calls),
            result: ProviderResult::Success("world".to_owned()),
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let (mut transport, mut channel, codec) = connect_test_client(address).await;
        let command = append_frame(request_id, session_id, "hello");

        let first = roundtrip(&mut transport, &mut channel, &codec, &command).await;
        let second = roundtrip(&mut transport, &mut channel, &codec, &command).await;
        let Message::ChatResponse(first) = first.message else {
            panic!("expected first chat response");
        };
        let Message::ChatResponse(second) = second.message else {
            panic!("expected replay chat response");
        };
        assert_eq!(first, second);
        assert_eq!(
            verification_service.events(session_id).await.unwrap().len(),
            2
        );
        assert_eq!(calls.lock().unwrap().len(), 2);

        transport.close().await.unwrap();
        server_task.await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn invalid_provider_response_is_safe_and_correlated() {
        let session_id = SessionId::new();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new(), Timestamp::now_utc())
            .await
            .unwrap();
        let request_id = RequestId::new();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Failure {
                kind: agent::ErrorKind::InvalidResponse,
                message: "oversized provider response sentinel".to_owned(),
            },
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let server_task = ::tokio::spawn(endpoint.serve_once(server));
        let (mut transport, mut channel, codec) = connect_test_client(address).await;

        let response = roundtrip(
            &mut transport,
            &mut channel,
            &codec,
            &append_frame(request_id, session_id, "hello"),
        )
        .await;
        let Message::Error {
            request_id: response_id,
            error,
        } = response.message
        else {
            panic!("expected invalid provider response error");
        };
        assert_eq!(response_id, Some(request_id.into_uuid()));
        assert_eq!(error.code, WireErrorCode::Internal);
        assert_eq!(error.message, "model request failed");
        assert!(!error.message.contains("oversized"));

        transport.close().await.unwrap();
        server_task.await.unwrap().unwrap();
    }

    #[::tokio::test]
    async fn idle_accept_timeout_does_not_stop_the_endpoint() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("unused".to_owned()),
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let config = MasterConfig::new(4)
            .unwrap()
            .with_io_timeout(Duration::from_millis(20))
            .unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider))
            .unwrap()
            .with_config(config);
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
            drop(shutdown_receiver.await);
        }));

        ::tokio::time::sleep(Duration::from_millis(80)).await;
        let (mut transport, _, _) = connect_test_client(address).await;
        transport.close().await.unwrap();
        shutdown_sender.send(()).unwrap();
        ::tokio::time::timeout(Duration::from_secs(1), server_task)
            .await
            .expect("idle endpoint should drain after shutdown")
            .unwrap()
            .unwrap();
    }

    #[::tokio::test]
    async fn expected_peer_fault_does_not_stop_other_clients() {
        let session_id = SessionId::new();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new(), Timestamp::now_utc())
            .await
            .unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("survived".to_owned()),
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
            drop(shutdown_receiver.await);
        }));

        let (mut invalid_transport, _, _) = connect_test_client(address).await;
        invalid_transport.send(vec![0_u8].into()).await.unwrap();
        drop(invalid_transport);

        let (mut valid_transport, mut channel, codec) = connect_test_client(address).await;
        let response = roundtrip(
            &mut valid_transport,
            &mut channel,
            &codec,
            &append_frame(RequestId::new(), session_id, "still serving"),
        )
        .await;
        assert!(matches!(response.message, Message::ChatResponse(_)));

        valid_transport.close().await.unwrap();
        shutdown_sender.send(()).unwrap();
        ::tokio::time::timeout(Duration::from_secs(1), server_task)
            .await
            .expect("peer fault endpoint should drain after shutdown")
            .unwrap()
            .unwrap();
    }

    #[::tokio::test]
    async fn unexpected_handler_cancellation_is_supervised_as_fatal() {
        let task = ::tokio::spawn(std::future::pending::<Result<(), Error>>());
        task.abort();
        let result = supervised_handler_result(task.await);
        assert!(matches!(result, Err(error) if error.kind() == ErrorKind::Lifecycle));
    }

    #[::tokio::test]
    async fn owned_blocking_tasks_are_joined_during_drain() {
        let owner = BlockingTaskOwner::new();
        let completed = Arc::new(AtomicBool::new(false));
        let task_completed = Arc::clone(&completed);
        let task = ::tokio::task::spawn_blocking(move || {
            std::thread::sleep(Duration::from_millis(20));
            task_completed.store(true, Ordering::SeqCst);
        });
        owner.track(task).unwrap();
        assert!(owner.drain(Duration::from_secs(1)).await.is_none());
        assert!(completed.load(Ordering::SeqCst));
    }

    #[::tokio::test]
    async fn shutdown_cancels_stalled_handshake() {
        let service = open_master("sqlite::memory:").await.unwrap();
        let provider = RecordingProvider {
            calls: Arc::new(Mutex::new(Vec::new())),
            result: ProviderResult::Success("world".to_owned()),
        };
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service, Arc::new(provider)).unwrap();
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
            drop(shutdown_receiver.await);
        }));
        let transport = ClientTransport::connect(&format!("ws://{address}"))
            .await
            .unwrap();
        shutdown_sender.send(()).unwrap();
        ::tokio::time::timeout(Duration::from_secs(1), server_task)
            .await
            .expect("stalled handshake should cancel promptly")
            .unwrap()
            .unwrap();
        drop(transport);
    }

    #[::tokio::test]
    async fn shutdown_cancels_pending_provider() {
        let session_id = SessionId::new();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new(), Timestamp::now_utc())
            .await
            .unwrap();
        let state = Arc::new(PendingState {
            started: ::tokio::sync::Notify::new(),
            dropped: AtomicBool::new(false),
        });
        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(
            service,
            Arc::new(PendingProvider {
                state: Arc::clone(&state),
            }),
        )
        .unwrap();
        let (shutdown_sender, shutdown_receiver) = ::tokio::sync::oneshot::channel();
        let server_task = ::tokio::spawn(endpoint.serve_with_shutdown(server, async move {
            drop(shutdown_receiver.await);
        }));
        let (mut transport, mut channel, codec) = connect_test_client(address).await;
        transport
            .send(
                channel
                    .encrypt(
                        &codec
                            .encode(&append_frame(RequestId::new(), session_id, "hello"))
                            .unwrap(),
                    )
                    .unwrap()
                    .into(),
            )
            .await
            .unwrap();
        state.started.notified().await;
        shutdown_sender.send(()).unwrap();
        ::tokio::time::timeout(Duration::from_secs(1), server_task)
            .await
            .expect("pending provider should cancel promptly")
            .unwrap()
            .unwrap();
        assert!(state.dropped.load(Ordering::SeqCst));
        drop(transport);
    }
}
