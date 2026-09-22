#![allow(
    unused_imports,
    reason = "these shared test helpers pull in crate-internal items directly, not master's prelude"
)]
use crate::prelude::*;

use super::*;
use crate::config::*;
use crate::connection::*;
use crate::queue_wire::*;
use crate::wire::*;
use ::tokio::task::{JoinError, JoinHandle};
use agent::ChatResponse as AgentChatResponse;
use agent::{ChatRequest, ChatRole, ModelProvider};
use agent_openai::{OpenAiConfig, model_provider};
use client_core::Client;
use codec_json::JsonCodec;
use domain::ProjectId;
use exec::Cancellation;
use id_base::{EventId, RequestId, SessionId};
use key_store::{FileKeyStore, KeyStore, OsKeyStore};
use master_services::MasterService;
use protocol::{
    Command, Cursor, Frame, Message, ResumeQueueRequest, ResumeRequest, WireError, WireErrorCode,
};
use replica::to_wire_event;
use replica_sqlite::SqliteReplicaStore;
use secure_channel::PeerIdentity;
use secure_channel::re_exports::NoiseKeyPair;
use secure_channel::{ClientConfig, ClientHandshake, ServerConfig, ServerHandshake};
use session::SessionStatus;
use session::{
    AppendResult, CreateResult, EventInput, IdempotencyKey, Session, SessionEventPage,
    SessionRepository,
};
use session_sqlite::SqliteSessionRepository;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
};
use time_base::Timestamp;
use transport_client::{ClientTransport, ErrorKind as TransportErrorKind};
use transport_server::ServerTransport;

mod config;
mod connection;
mod queue;
mod streaming;

const FIXTURE_TIMEOUT: Duration = Duration::from_secs(5);

static MODEL_CONFIG_FIXTURE_ID: AtomicUsize = AtomicUsize::new(0);
static CURRENT_DIRECTORY_LOCK: Mutex<()> = Mutex::new(());
static MODEL_PROFILE_MUTATION_TEST_LOCK: Mutex<()> = Mutex::new(());

struct ModelConfigFixture {
    path: PathBuf,
}

impl ModelConfigFixture {
    fn new() -> Self {
        let identifier = MODEL_CONFIG_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "tau-master-model-config-{}-{identifier}",
            std::process::id()
        ));
        std::fs::create_dir(&path).expect("model configuration fixture directory should create");
        Self { path }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for ModelConfigFixture {
    fn drop(&mut self) {
        let _remove_result = std::fs::remove_dir_all(&self.path);
    }
}

struct CurrentDirectoryGuard {
    original: PathBuf,
}

impl CurrentDirectoryGuard {
    fn enter(path: &Path) -> Self {
        let original = std::env::current_dir().expect("current directory should be available");
        std::env::set_current_dir(path).expect("fixture current directory should be selectable");
        Self { original }
    }
}

impl Drop for CurrentDirectoryGuard {
    fn drop(&mut self) {
        let _restore_result = std::env::set_current_dir(&self.original);
    }
}

fn credential_settings(
    backend: Option<&str>,
    filesystem_path: Option<&str>,
) -> CredentialStoreSettings {
    CredentialStoreSettings {
        backend: backend.map(str::to_owned),
        filesystem_path: filesystem_path.map(PathBuf::from),
    }
}

type RecordedHistory = Vec<(ChatRole, String)>;
type RecordedCall = (RequestId, String, RecordedHistory);

#[derive(Clone)]
struct RecordingProvider {
    calls: Arc<Mutex<Vec<RecordedCall>>>,
    result: ProviderResult,
}

struct NonCloneRepository;

#[derive(Clone)]
struct FailNextAssistantRepository {
    inner: session_sqlite::SqliteSessionRepository,
    fail_next: Arc<AtomicBool>,
    fail_next_execution: Arc<AtomicBool>,
}

#[derive(Debug)]
struct NonCloneRepositoryError;

impl std::fmt::Display for NonCloneRepositoryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("non-clone repository fixture failed")
    }
}

impl std::error::Error for NonCloneRepositoryError {}

type TestRepositoryFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

impl SessionRepository for NonCloneRepository {
    type Error = NonCloneRepositoryError;

    fn create<'a>(&'a self, _: Session) -> TestRepositoryFuture<'a, Result<(), Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn load_created<'a>(
        &'a self,
        _: IdempotencyKey,
    ) -> TestRepositoryFuture<'a, Result<Option<CreateResult>, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn create_idempotent<'a>(
        &'a self,
        _: Session,
        _: IdempotencyKey,
    ) -> TestRepositoryFuture<'a, Result<CreateResult, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn load<'a>(
        &'a self,
        _: SessionId,
    ) -> TestRepositoryFuture<'a, Result<Option<Session>, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn load_page<'a>(
        &'a self,
        _: SessionId,
        _: u64,
        _: usize,
    ) -> TestRepositoryFuture<'a, Result<Option<SessionEventPage>, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn list_sessions<'a>(
        &'a self,
        _: Option<SessionId>,
        _: usize,
    ) -> TestRepositoryFuture<'a, Result<session::SessionListPage, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn append<'a>(
        &'a self,
        _: SessionId,
        _: EventInput,
    ) -> TestRepositoryFuture<'a, Result<Session, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn append_idempotent<'a>(
        &'a self,
        _: SessionId,
        _: IdempotencyKey,
        _: EventInput,
    ) -> TestRepositoryFuture<'a, Result<AppendResult, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn reserve_execution_attempt<'a>(
        &'a self,
        _: SessionId,
        _: IdempotencyKey,
    ) -> TestRepositoryFuture<'a, Result<session::ExecutionAttemptReservation, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn load_command_identity<'a>(
        &'a self,
        _: SessionId,
        _: RequestId,
    ) -> TestRepositoryFuture<'a, Result<Option<id_base::CommandIdentity>, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn load_assistant_response<'a>(
        &'a self,
        _: SessionId,
        _: RequestId,
    ) -> TestRepositoryFuture<'a, Result<Option<event_log::LogEvent>, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }

    fn append_assistant_response<'a>(
        &'a self,
        _: SessionId,
        _: RequestId,
        _: EventInput,
    ) -> TestRepositoryFuture<'a, Result<AppendResult, Self::Error>> {
        Box::pin(async { Err(NonCloneRepositoryError) })
    }
}

impl SessionRepository for FailNextAssistantRepository {
    type Error = session_sqlite::Error;

    fn create<'a>(&'a self, session: Session) -> TestRepositoryFuture<'a, Result<(), Self::Error>> {
        Box::pin(self.inner.create_session(session))
    }

    fn load_created<'a>(
        &'a self,
        key: IdempotencyKey,
    ) -> TestRepositoryFuture<'a, Result<Option<CreateResult>, Self::Error>> {
        Box::pin(self.inner.load_created_session(key))
    }

    fn create_idempotent<'a>(
        &'a self,
        session: Session,
        key: IdempotencyKey,
    ) -> TestRepositoryFuture<'a, Result<CreateResult, Self::Error>> {
        Box::pin(self.inner.create_session_idempotent(session, key))
    }

    fn load<'a>(
        &'a self,
        session_id: SessionId,
    ) -> TestRepositoryFuture<'a, Result<Option<Session>, Self::Error>> {
        Box::pin(self.inner.load_session(session_id))
    }

    fn load_page<'a>(
        &'a self,
        session_id: SessionId,
        next_sequence: u64,
        page_events: usize,
    ) -> TestRepositoryFuture<'a, Result<Option<SessionEventPage>, Self::Error>> {
        Box::pin(
            self.inner
                .load_event_page(session_id, next_sequence, page_events),
        )
    }

    fn list_sessions<'a>(
        &'a self,
        after: Option<SessionId>,
        page_sessions: usize,
    ) -> TestRepositoryFuture<'a, Result<session::SessionListPage, Self::Error>> {
        Box::pin(self.inner.list_session_summaries(after, page_sessions))
    }

    fn append<'a>(
        &'a self,
        session_id: SessionId,
        input: EventInput,
    ) -> TestRepositoryFuture<'a, Result<Session, Self::Error>> {
        Box::pin(self.inner.append_event(session_id, input))
    }

    fn append_idempotent<'a>(
        &'a self,
        session_id: SessionId,
        key: IdempotencyKey,
        input: EventInput,
    ) -> TestRepositoryFuture<'a, Result<AppendResult, Self::Error>> {
        if matches!(input.payload(), event_log::EventPayload::ExecutionResult(_))
            && self.fail_next_execution.swap(false, Ordering::SeqCst)
        {
            return Box::pin(async {
                Err(session_sqlite::Error::new(
                    session_sqlite::ErrorKind::Database,
                    "injected execution persistence failure",
                ))
            });
        }
        Box::pin(self.inner.append_idempotent_event(session_id, key, input))
    }

    fn reserve_execution_attempt<'a>(
        &'a self,
        session_id: SessionId,
        key: IdempotencyKey,
    ) -> TestRepositoryFuture<'a, Result<session::ExecutionAttemptReservation, Self::Error>> {
        Box::pin(self.inner.reserve_execution_attempt(session_id, key))
    }

    fn load_command_identity<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> TestRepositoryFuture<'a, Result<Option<id_base::CommandIdentity>, Self::Error>> {
        Box::pin(
            self.inner
                .load_command_identity_record(session_id, request_id),
        )
    }

    fn load_assistant_response<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> TestRepositoryFuture<'a, Result<Option<event_log::LogEvent>, Self::Error>> {
        Box::pin(
            self.inner
                .load_assistant_response_event(session_id, request_id),
        )
    }

    fn append_assistant_response<'a>(
        &'a self,
        session_id: SessionId,
        request_id: RequestId,
        input: EventInput,
    ) -> TestRepositoryFuture<'a, Result<AppendResult, Self::Error>> {
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return Box::pin(async {
                Err(session_sqlite::Error::new(
                    session_sqlite::ErrorKind::Database,
                    "injected assistant persistence failure",
                ))
            });
        }
        Box::pin(
            self.inner
                .append_assistant_response_event(session_id, request_id, input),
        )
    }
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
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
        self.calls
            .lock()
            .expect("recording provider lock is not poisoned")
            .push((
                request.request_id(),
                request.content().to_owned(),
                request
                    .history()
                    .iter()
                    .map(|turn| (turn.role(), turn.content().to_owned()))
                    .collect(),
            ));
        let result = self.result.clone();
        Box::pin(async move {
            match result {
                ProviderResult::Success(content) => {
                    AgentChatResponse::try_new(content).map(agent::ChatOutcome::Message)
                }
                ProviderResult::Failure { kind, message } => Err(agent::Error::new(kind, message)),
            }
        })
    }
}

/// Deterministic provider fixture for queue-worker ordering tests. The
/// first completion waits until the test opens the gate; subsequent calls
/// share the same gate so no provider work can finish ahead of that
/// explicit release.
#[derive(Clone)]
struct GatedRecordingProvider {
    calls: Arc<Mutex<Vec<RecordedCall>>>,
    started: Arc<::tokio::sync::Notify>,
    released: Arc<AtomicBool>,
    release: Arc<::tokio::sync::Notify>,
}

impl ModelProvider for GatedRecordingProvider {
    fn complete<'a>(
        &'a self,
        request: ChatRequest,
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
        self.calls
            .lock()
            .expect("gated recording provider lock is not poisoned")
            .push((
                request.request_id(),
                request.content().to_owned(),
                request
                    .history()
                    .iter()
                    .map(|turn| (turn.role(), turn.content().to_owned()))
                    .collect(),
            ));
        self.started.notify_one();
        let released = Arc::clone(&self.released);
        let release = Arc::clone(&self.release);
        let content = request.content().to_owned();
        Box::pin(async move {
            while !released.load(Ordering::SeqCst) {
                release.notified().await;
            }
            AgentChatResponse::try_new(format!("completed {content}"))
                .map(agent::ChatOutcome::Message)
        })
    }
}

struct DuplicateToolCallProvider;

impl ModelProvider for DuplicateToolCallProvider {
    fn complete<'a>(
        &'a self,
        _: ChatRequest,
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
        Box::pin(async move {
            let call = agent::ToolCall::try_new("duplicate", "count", "{}")?;
            // Deliberately bypass `try_tool_calls`, as a third-party
            // provider can construct this public enum variant directly.
            Ok(agent::ChatOutcome::ToolCalls(vec![call.clone(), call]))
        })
    }
}

struct CountingTool {
    definition: agent::ToolDefinition,
    invocations: Arc<AtomicUsize>,
}

impl agent::Tool for CountingTool {
    fn definition(&self) -> &agent::ToolDefinition {
        &self.definition
    }

    fn invoke<'a>(
        &'a self,
        call: &'a agent::ToolCall,
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ToolResult, agent::Error>> {
        self.invocations.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { agent::ToolResult::try_new(call.id().clone(), "ran") })
    }
}

/// A fake streaming provider: yields a fixed sequence of deltas, then
/// either ends cleanly or hangs forever (to drive a deadline timeout).
/// Never falls back to `complete`, so a test using it fails loudly if
/// the master ever calls the non-streaming port instead.
#[derive(Clone)]
struct StreamingProvider {
    deltas: Vec<String>,
    /// Emitted as a trailing empty-text delta, if set, mirroring a
    /// provider's usage-only final SSE chunk.
    final_usage: Option<agent::ChatUsage>,
    hang_at_end: bool,
    stream_calls: Arc<Mutex<u32>>,
}

impl ModelProvider for StreamingProvider {
    fn complete<'a>(
        &'a self,
        _request: ChatRequest,
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
        Box::pin(async move {
            Err(agent::Error::new(
                agent::ErrorKind::Internal,
                "streaming fixture does not support non-streaming completion",
            ))
        })
    }

    fn stream<'a>(
        &'a self,
        _request: ChatRequest,
    ) -> agent::re_exports::BoxFuture<
        'a,
        Result<
            agent::re_exports::BoxStream<'a, Result<agent::ChatDelta, agent::Error>>,
            agent::Error,
        >,
    > {
        *self
            .stream_calls
            .lock()
            .expect("streaming provider lock is not poisoned") += 1;
        let mut deltas: Vec<agent::ChatDelta> = self
            .deltas
            .iter()
            .cloned()
            .map(|text| agent::ChatDelta { text, usage: None })
            .collect();
        if let Some(usage) = self.final_usage {
            deltas.push(agent::ChatDelta {
                text: String::new(),
                usage: Some(usage),
            });
        }
        let hang_at_end = self.hang_at_end;
        Box::pin(async move {
            let stream = futures_util::stream::unfold(
                (0_usize, deltas, hang_at_end),
                |(index, deltas, hang_at_end)| async move {
                    if let Some(delta) = deltas.get(index).cloned() {
                        Some((Ok(delta), (index + 1, deltas, hang_at_end)))
                    } else if hang_at_end {
                        std::future::pending::<()>().await;
                        None
                    } else {
                        None
                    }
                },
            );
            Ok(Box::pin(stream)
                as agent::re_exports::BoxStream<
                    '_,
                    Result<agent::ChatDelta, agent::Error>,
                >)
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
    type Output = Result<agent::ChatOutcome, agent::Error>;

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
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
        self.state.started.notify_one();
        Box::pin(PendingCompletion {
            state: Arc::clone(&self.state),
        })
    }
}

fn test_peer_identity() -> PeerIdentity {
    let mut client_handshake = ClientHandshake::new(ClientConfig::development().unwrap()).unwrap();
    let mut server_handshake = ServerHandshake::new(ServerConfig::development().unwrap()).unwrap();
    let first = client_handshake.start().unwrap();
    let second = server_handshake.receive(&first).unwrap().unwrap();
    let third = client_handshake.receive(&second).unwrap().unwrap();
    assert!(server_handshake.receive(&third).unwrap().is_none());
    client_handshake.finish().unwrap().peer_identity().clone()
}

fn fixture_deadline() -> Instant {
    Instant::now() + FIXTURE_TIMEOUT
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
    send_frame_until(transport, channel, codec, frame, deadline).await;
    recv_frame_until(transport, channel, codec, deadline).await
}

/// Like [`roundtrip_until`], but for a trusted, subscribed connection
/// that may also receive unsolicited [`Message::QueueChanged`] pushes
/// (`request_id: None`) interleaved with correlated replies. Discards
/// those pushes and returns the first frame that actually answers this
/// request, mirroring how a real client discriminates pushes from
/// replies instead of assuming one reply per request on the wire.
async fn roundtrip_skipping_notifications(
    transport: &mut ClientTransport,
    channel: &mut secure_channel::SecureChannel,
    codec: &JsonCodec,
    frame: &Frame,
    deadline: Instant,
) -> Frame {
    send_frame_until(transport, channel, codec, frame, deadline).await;
    loop {
        let received = recv_frame_until(transport, channel, codec, deadline).await;
        let is_unsolicited_push = matches!(
            &received.message,
            Message::QueueChanged(change) if change.request_id.is_none()
        );
        if !is_unsolicited_push {
            return received;
        }
    }
}

async fn send_frame_until(
    transport: &mut ClientTransport,
    channel: &mut secure_channel::SecureChannel,
    codec: &JsonCodec,
    frame: &Frame,
    deadline: Instant,
) {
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
}

async fn recv_frame_until(
    transport: &mut ClientTransport,
    channel: &mut secure_channel::SecureChannel,
    codec: &JsonCodec,
    deadline: Instant,
) -> Frame {
    codec
        .decode_frame(
            &channel
                .decrypt(transport.recv_until(deadline).await.unwrap().unwrap())
                .unwrap(),
        )
        .unwrap()
}

async fn join_fixture<T>(mut task: JoinHandle<T>, deadline: Instant) -> Result<T, JoinError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    match ::tokio::time::timeout(remaining, &mut task).await {
        Ok(result) => result,
        Err(_) => {
            task.abort();
            task.await
        }
    }
}

fn append_frame(request_id: RequestId, session_id: SessionId, content: &str) -> Frame {
    Frame::new(Message::Command(Command::AppendMessage {
        request_id: request_id.into_uuid(),
        session_id: session_id.into_uuid(),
        content: content.to_owned(),
    }))
}

#[cfg(target_os = "linux")]
async fn git_fixture(root: &std::path::Path, arguments: &[&str]) {
    let status = ::tokio::time::timeout(
        FIXTURE_TIMEOUT,
        ::tokio::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(arguments)
            .env("GIT_TERMINAL_PROMPT", "0")
            .status(),
    )
    .await
    .expect("git fixture deadline")
    .expect("git fixture spawn");
    assert!(
        status.success(),
        "git fixture command failed: {arguments:?}"
    );
}

/// A fake provider that requests one `run_command` tool call on its
/// first invocation for a given request id, then returns a final message
/// once that request carries tool activity. Records every request it
/// sees so a test can inspect what tool result master fed back.
#[derive(Clone, Default)]
struct ToolCallingProvider {
    calls: Arc<Mutex<Vec<ChatRequest>>>,
}

impl ModelProvider for ToolCallingProvider {
    fn complete<'a>(
        &'a self,
        request: ChatRequest,
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
        let has_tool_activity = !request.tool_activity().is_empty();
        self.calls
            .lock()
            .expect("tool calling provider lock is not poisoned")
            .push(request);
        Box::pin(async move {
            if has_tool_activity {
                agent::ChatResponse::try_new("final answer").map(agent::ChatOutcome::Message)
            } else {
                let call = agent::ToolCall::try_new(
                    "call-1",
                    "run_command",
                    r#"{"command":"printf tau-tool-output"}"#,
                )
                .unwrap();
                agent::ChatOutcome::try_tool_calls(vec![call])
            }
        })
    }
}

#[derive(Clone)]
struct TimeoutToolProvider {
    command: String,
}

impl ModelProvider for TimeoutToolProvider {
    fn complete<'a>(
        &'a self,
        request: ChatRequest,
    ) -> agent::re_exports::BoxFuture<'a, Result<agent::ChatOutcome, agent::Error>> {
        let has_tool_activity = !request.tool_activity().is_empty();
        let command = self.command.clone();
        Box::pin(async move {
            if has_tool_activity {
                agent::ChatResponse::try_new("must not persist").map(agent::ChatOutcome::Message)
            } else {
                let encoded_command = String::from_utf8(
                    json_base::serde_json::to_vec(&command).map_err(|error| {
                        agent::Error::new(
                            agent::ErrorKind::Internal,
                            format!("fixture tool arguments are invalid: {error}"),
                        )
                    })?,
                )
                .map_err(|error| {
                    agent::Error::new(
                        agent::ErrorKind::Internal,
                        format!("fixture tool arguments are not UTF-8: {error}"),
                    )
                })?;
                let arguments = format!(r#"{{"command":{encoded_command}}}"#);
                let call = agent::ToolCall::try_new("timeout-call", "run_command", arguments)?;
                agent::ChatOutcome::try_tool_calls(vec![call])
            }
        })
    }
}

async fn queue_test_endpoint() -> (MasterEndpoint<SqliteSessionRepository>, PeerIdentity) {
    let service = open_master("sqlite::memory:").await.unwrap();
    let queue_repository = service.repository();
    let provider = RecordingProvider {
        calls: Arc::new(Mutex::new(Vec::new())),
        result: ProviderResult::Success("unused".to_owned()),
    };
    let endpoint = MasterEndpoint::new(service, Arc::new(provider))
        .unwrap()
        .with_queue_repository(queue_repository);
    (endpoint, test_peer_identity())
}

async fn create_test_session(
    endpoint: &MasterEndpoint<SqliteSessionRepository>,
    peer: &PeerIdentity,
) -> id_base::Id {
    let response = endpoint
        .handle_command(
            Command::CreateSession {
                request_id: RequestId::new().unwrap().into_uuid(),
            },
            peer,
        )
        .await
        .unwrap();
    let Message::CommandEvent(created) = response.message else {
        panic!("expected correlated create-session event");
    };
    created.session_id
}
