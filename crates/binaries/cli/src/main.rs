#![forbid(unsafe_code)]

use std::{
    collections::BTreeMap,
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant},
};

use clap::Parser;
use client_core::Client;
use codec_json::JsonCodec;
use command_args::{Cli, Command as CliCommand, CredentialBackend, QueueCommand};
use id_base::{CommandIdentity, Id, RequestId, SessionId};
use key_store::{DeviceCredential, FileKeyStore, KeyStore, OsKeyStore};
use observe_base::tracing::{debug, info, warn};
use output::{Output, QueueOutput, SessionListOutput};
use pending::PendingStore;
#[cfg(test)]
use protocol::ChatResponse;
use protocol::Message;
use replica_sqlite::SqliteReplicaStore;
use secure_channel::{ClientConfig, ClientHandshake, SecureChannel};
use transport_client::ClientTransport;

const IO_TIMEOUT: Duration = Duration::from_secs(30);

error_base::define_error!(
    Error,
    ErrorKind,
    cli_err {
        Startup,
        Replica,
        Transport,
        Codec,
        Protocol,
        SecureChannel,
        KeyStore,
        Pairing,
        Entropy,
        Pending,
        Output
    }
);

#[derive(Default)]
struct FailureContext {
    request_id: Option<RequestId>,
    session_id: Option<SessionId>,
}

async fn run(cli: Cli, context: &mut FailureContext) -> Result<(), Error> {
    let configured_session_id = parse_configured_session_id(cli.session_id.as_deref())?;
    context.session_id = configured_session_id;
    let explicit_request_id = parse_explicit_request_id(cli.command.request_id())?;
    context.request_id = explicit_request_id;
    let environment_database = match std::env::var("TAU_REPLICA_DATABASE") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => {
            return Err(cli_err!(
                Startup,
                "TAU_REPLICA_DATABASE is not valid Unicode",
                error,
            ));
        }
    };
    let command_name = cli.command.name();
    let database_url = select_replica_database(
        cli.replica_database,
        environment_database,
        matches!(cli.command, CliCommand::Status),
    )?;
    let store = SqliteReplicaStore::connect(&database_url)
        .await
        .map_err(|error| cli_err!(Replica, "failed to open the replica database", error,))?;

    if matches!(cli.command, CliCommand::Status) {
        let session_id = configured_session_id.ok_or_else(missing_session_id)?;
        let client = Client::load(store, session_id)
            .await
            .map_err(|error| cli_err!(Replica, "failed to load the client replica", error,))?;
        return write_client_output(command_name, None, &client, "local", None);
    }
    if !matches!(
        cli.command,
        CliCommand::CreateSession { .. } | CliCommand::ListSessions { .. }
    ) && configured_session_id.is_none()
    {
        return Err(missing_session_id());
    }

    let master_url = cli.master_url.unwrap_or_else(|| {
        std::env::var("TAU_MASTER_URL").unwrap_or_else(|_| "ws://127.0.0.1:4321".to_owned())
    });
    let pending_file_override = cli
        .pending_file
        .clone()
        .or_else(|| std::env::var_os("TAU_PENDING_COMMAND").map(Into::into));
    let pending_path = pending_file_override
        .clone()
        .unwrap_or_else(|| PathBuf::from(".tau/pending-command.json"));
    let pending_store = PendingStore::new(pending_path.clone());
    let key_store = select_key_store(cli.credential_backend, cli.key_store)?;
    let (key_store, identity, credential) = load_key_material(key_store).await?;
    if let Some(credential) = &credential
        && credential.device_static_key() != identity.public_key()
    {
        return Err(cli_err!(
            KeyStore,
            "persisted device credential does not belong to the client identity"
        ));
    }
    let pairing_code = if credential.is_none() {
        Some(std::env::var("TAU_PAIRING_CODE").map_err(|error| {
            cli_err!(
                Pairing,
                "TAU_PAIRING_CODE is required before the client is paired",
                error,
            )
        })?)
    } else {
        None
    };
    let expected_master_key = if let Some(credential) = &credential {
        credential.master_static_key().to_vec()
    } else {
        let encoded = std::env::var("TAU_MASTER_STATIC_KEY").map_err(|error| {
            cli_err!(
                Pairing,
                "TAU_MASTER_STATIC_KEY is required before first pairing",
                error,
            )
        })?;
        decode_hex_key(&encoded)?
    };

    let (mut transport, mut channel) =
        establish_session(&master_url, &identity, &expected_master_key).await?;
    let codec = JsonCodec::default();

    if let Some(pairing_code) = pairing_code {
        info!("pairing with master");
        let request_id = RequestId::new().map_err(id_error)?;
        let pair = client_core::pair_frame(request_id, pairing_code);
        send_frame(&mut transport, &mut channel, &codec, &pair).await?;
        let frame = receive_frame(&mut transport, &mut channel, &codec).await?;
        let Message::Pairing(response) = frame.message else {
            return Err(cli_err!(
                Pairing,
                "master did not return a pairing response"
            ));
        };
        if RequestId::from(response.request_id) != request_id
            || response.device_static_key != identity.public_key()
            || response.master_static_key != channel.peer_identity().as_bytes()
        {
            return Err(cli_err!(
                Pairing,
                "master returned an invalid pairing credential"
            ));
        }
        let credential =
            DeviceCredential::new(response.device_static_key, response.master_static_key).map_err(
                |error| cli_err!(KeyStore, "master returned invalid key material", error,),
            )?;
        save_device_credential(&key_store, credential).await?;
        info!("pairing succeeded");
    }

    if let CliCommand::CreateSession { request_id: _ } = &cli.command {
        if configured_session_id.is_some() {
            return Err(cli_err!(
                Startup,
                "create-session does not accept an existing session id"
            ));
        }
        let identity = protocol::Command::CreateSession {
            request_id: Id::nil(),
        }
        .identity();
        let request_id = pending_store.acquire(identity, explicit_request_id).await?;
        context.request_id = Some(request_id);
        let command = client_core::create_session_frame(request_id);
        send_frame(&mut transport, &mut channel, &codec, &command).await?;
        let frame = receive_frame(&mut transport, &mut channel, &codec).await?;
        let response = correlated_command_event(frame, request_id)?;
        context.session_id = Some(SessionId::from(response.session_id));
        let client = Client::from_created_response(store, request_id, response)
            .await
            .map_err(|error| {
                cli_err!(Replica, "failed to initialize the created session", error,)
            })?;
        pending_store.clear(request_id, identity).await?;
        write_client_output(command_name, Some(request_id), &client, "committed", None)?;
        close_transport(&mut transport).await?;
        return Ok(());
    }

    if let CliCommand::ListSessions {
        request_id: _,
        after,
        page_sessions,
    } = &cli.command
    {
        let request_id = match explicit_request_id {
            Some(request_id) => request_id,
            None => RequestId::new().map_err(id_error)?,
        };
        context.request_id = Some(request_id);
        let after_id = after
            .as_deref()
            .map(parse_session_id)
            .transpose()?
            .map_or(Id::nil(), Into::into);
        let list_command =
            protocol::Frame::new(Message::Command(protocol::Command::ListSessions {
                request_id: request_id.into(),
                after: after_id,
                page_sessions: *page_sessions,
            }));
        send_frame(&mut transport, &mut channel, &codec, &list_command).await?;
        let frame = receive_frame(&mut transport, &mut channel, &codec).await?;
        let Message::SessionList(response) = frame.message else {
            return Err(cli_err!(
                Protocol,
                "master did not return a session list response"
            ));
        };
        if RequestId::from(response.request_id) != request_id {
            return Err(cli_err!(
                Protocol,
                "session list response request id does not match"
            ));
        }
        SessionListOutput::write(command_name, request_id, &response)?;
        close_transport(&mut transport).await?;
        return Ok(());
    }

    let session_id = configured_session_id.ok_or_else(missing_session_id)?;
    let mut client = Client::load(store, session_id)
        .await
        .map_err(|error| cli_err!(Replica, "failed to load the client replica", error,))?;

    let resume_deadline = operation_deadline();
    let mut resume_exchange = TransportResumeExchange {
        transport: &mut transport,
        channel: &mut channel,
        codec: &codec,
        deadline: resume_deadline,
    };
    debug!("synchronizing local replica with master");
    resume_until_complete(&mut client, &mut resume_exchange).await?;
    debug!("replica synchronized");

    let mut queue_exchange = TransportResumeExchange {
        transport: &mut transport,
        channel: &mut channel,
        codec: &codec,
        deadline: operation_deadline(),
    };
    resume_queue_until_complete(&mut client, &mut queue_exchange).await?;

    match cli.command {
        CliCommand::Checkpoints => {
            let snapshot = client.snapshot();
            let checkpoints:Vec<_>=snapshot.checkpoints().iter().map(|checkpoint|serde_json::json!({"sequence":checkpoint.sequence(),"label":checkpoint.label()})).collect();
            println!(
                "{}",
                serde_json::json!({"session_id":session_id.into_uuid().to_string(),"checkpoints":checkpoints})
            );
        }
        CliCommand::ApprovalList
        | CliCommand::ApprovalRespond { .. }
        | CliCommand::WorkspaceStatus
        | CliCommand::WorkspaceCommit { .. }
        | CliCommand::WorkspaceApply { .. }
        | CliCommand::WorkspaceOutput { .. }
        | CliCommand::WorkspaceCleanup => {
            let template =
                workflow_cli_frame(&client, &cli.command, RequestId::from_uuid(Id::nil()))?;
            let mutating = matches!(
                cli.command,
                CliCommand::WorkspaceCommit { .. } | CliCommand::WorkspaceApply { .. }
            );
            let identity = command_identity(template)?;
            let request_id = if mutating {
                pending_store.acquire(identity, explicit_request_id).await?
            } else {
                RequestId::new().map_err(id_error)?
            };
            context.request_id = Some(request_id);
            let frame = workflow_cli_frame(&client, &cli.command, request_id)?;
            send_frame(&mut transport, &mut channel, &codec, &frame).await?;
            let response = receive_workflow_response(
                &mut transport,
                &mut channel,
                &codec,
                &mut client,
                request_id,
            )
            .await?;
            validate_workflow_response_session(&response, session_id)?;
            println!(
                "{}",
                serde_json::to_string(&response.message).map_err(|error| cli_err!(
                    Output,
                    "failed to encode coding workflow response",
                    error
                ))?
            );
            if mutating {
                pending_store.clear(request_id, identity).await?;
            }
        }
        CliCommand::Resume => {
            write_client_output(command_name, None, &client, "synchronized", None)?;
        }
        CliCommand::Chat => {
            // The default chat path is session-specific. An explicit pending-file
            // override deliberately shares its record with one-shot commands, so
            // an uncertain command remains retryable instead of being discarded
            // merely by entering the chat REPL.
            let chat_pending_store = chat_pending_store(
                &pending_store,
                pending_file_override.as_ref(),
                &pending_path,
                session_id,
            );
            let reconnect_config = ChatReconnectConfig {
                master_url: &master_url,
                identity: &identity,
                expected_master_key: &expected_master_key,
            };
            run_interactive_chat(
                &mut client,
                &mut transport,
                &mut channel,
                &codec,
                &chat_pending_store,
                session_id,
                &reconnect_config,
            )
            .await?;
        }
        CliCommand::Message {
            content,
            request_id: _,
        } => {
            let identity = command_identity(
                client.enqueue_message_command(RequestId::from_uuid(Id::nil()), &content),
            )?;
            let request_id = pending_store.acquire(identity, explicit_request_id).await?;
            context.request_id = Some(request_id);
            let command = client.enqueue_message_command(request_id, content);
            send_frame(&mut transport, &mut channel, &codec, &command).await?;
            let frame = receive_frame(&mut transport, &mut channel, &codec).await?;
            let accepted = correlated_queue_accepted(frame, request_id)?;
            pending_store.clear(request_id, identity).await?;
            QueueOutput::accepted(command_name, request_id, &accepted)?;
        }
        CliCommand::Checkpoint {
            label,
            request_id: _,
        } => {
            let identity = command_identity(
                client.create_checkpoint_command(RequestId::from_uuid(Id::nil()), &label),
            )?;
            let request_id = pending_store.acquire(identity, explicit_request_id).await?;
            context.request_id = Some(request_id);
            let command = client.create_checkpoint_command(request_id, label);
            send_frame(&mut transport, &mut channel, &codec, &command).await?;
            let response = correlated_command_event(
                receive_frame(&mut transport, &mut channel, &codec).await?,
                request_id,
            )?;
            client
                .apply_command_event(request_id, response)
                .await
                .map_err(|error| cli_err!(Protocol, "checkpoint response is invalid", error,))?;
            pending_store.clear(request_id, identity).await?;
            write_client_output(command_name, Some(request_id), &client, "committed", None)?;
        }
        CliCommand::Complete { request_id: _ } => {
            let identity =
                command_identity(client.complete_session_command(RequestId::from_uuid(Id::nil())))?;
            let request_id = pending_store.acquire(identity, explicit_request_id).await?;
            context.request_id = Some(request_id);
            let command = client.complete_session_command(request_id);
            send_frame(&mut transport, &mut channel, &codec, &command).await?;
            let response = correlated_command_event(
                receive_frame(&mut transport, &mut channel, &codec).await?,
                request_id,
            )?;
            client
                .apply_command_event(request_id, response)
                .await
                .map_err(|error| {
                    cli_err!(Protocol, "complete-session response is invalid", error,)
                })?;
            pending_store.clear(request_id, identity).await?;
            write_client_output(command_name, Some(request_id), &client, "committed", None)?;
        }
        CliCommand::Execute {
            workspace,
            revision,
            directory,
            environment,
            timeout_ms,
            output_limit,
            request_id: _,
            mut argv,
        } => {
            if argv.is_empty() {
                return Err(cli_err!(Startup, "execute requires a program"));
            }
            let program = argv.remove(0);
            let environment = parse_execution_environment(environment)?;
            let template = protocol::Command::EnqueueExecute {
                request_id: Id::nil(),
                session_id: session_id.into_uuid(),
                workspace: workspace.clone(),
                revision: revision.clone(),
                program: program.clone(),
                arguments: argv.clone(),
                directory: directory.clone(),
                environment: environment.clone(),
                timeout_ms,
                output_limit,
            };
            let identity = template.identity();
            let request_id = pending_store.acquire(identity, explicit_request_id).await?;
            context.request_id = Some(request_id);
            let frame = protocol::Frame::new(Message::Command(protocol::Command::EnqueueExecute {
                request_id: request_id.into_uuid(),
                session_id: session_id.into_uuid(),
                workspace,
                revision,
                program,
                arguments: argv,
                directory,
                environment,
                timeout_ms,
                output_limit,
            }));
            send_frame(&mut transport, &mut channel, &codec, &frame).await?;
            let accepted = correlated_queue_accepted(
                receive_frame(&mut transport, &mut channel, &codec).await?,
                request_id,
            )?;
            pending_store.clear(request_id, identity).await?;
            QueueOutput::accepted(command_name, request_id, &accepted)?;
        }
        CliCommand::Queue { command } => {
            run_queue_command(
                &mut client,
                &mut transport,
                &mut channel,
                &codec,
                &pending_store,
                command_name,
                command,
                explicit_request_id,
            )
            .await?;
        }
        CliCommand::Status | CliCommand::CreateSession { .. } | CliCommand::ListSessions { .. } => {
            return Err(cli_err!(Startup, "command dispatch is invalid"));
        }
    }
    close_transport(&mut transport).await
}

/// Connects to the master and completes the secure-channel handshake.
///
/// Shared by the initial connection in [`run`] and the chat REPL's
/// reconnect path, so a dropped connection can be re-established without
/// re-running pairing (which is a one-time, single-use operation handled by
/// the caller).
async fn establish_session(
    master_url: &str,
    identity: &secure_channel::re_exports::NoiseKeyPair,
    expected_master_key: &[u8],
) -> Result<(ClientTransport, SecureChannel), Error> {
    info!(master_url = %master_url, "connecting to master");
    let mut transport = ClientTransport::connect_until(master_url, operation_deadline())
        .await
        .inspect_err(|error| warn!(error = %error.message(), "failed to connect to master"))
        .map_err(|error| cli_err!(Transport, "failed to connect to the master", error,))?;
    debug!("transport connected; starting secure-channel handshake");
    let client_config = ClientConfig::new(identity.clone()).map_err(|error| {
        cli_err!(
            SecureChannel,
            "failed to initialize client configuration",
            error,
        )
    })?;
    let client_config = client_config
        .expected_server_static_key(expected_master_key.to_vec())
        .map_err(|error| {
            cli_err!(
                SecureChannel,
                "failed to initialize client configuration",
                error,
            )
        })?;
    let mut handshake = ClientHandshake::new(client_config)
        .map_err(|error| cli_err!(SecureChannel, "failed to initialize secure channel", error,))?;
    transport
        .send_until(
            handshake
                .start()
                .map_err(|error| {
                    cli_err!(SecureChannel, "failed to create client handshake", error,)
                })?
                .into(),
            operation_deadline(),
        )
        .await
        .map_err(|error| cli_err!(Transport, "failed to send client handshake", error,))?;
    let handshake_response = transport
        .recv_until(operation_deadline())
        .await
        .map_err(|error| cli_err!(Transport, "failed to receive server handshake", error,))?
        .ok_or_else(|| cli_err!(SecureChannel, "master closed during handshake"))?;
    let final_handshake = handshake
        .receive(&handshake_response)
        .map_err(|error| cli_err!(SecureChannel, "server handshake was rejected", error,))?
        .ok_or_else(|| cli_err!(SecureChannel, "server sent an incomplete handshake"))?;
    transport
        .send_until(final_handshake.into(), operation_deadline())
        .await
        .map_err(|error| cli_err!(Transport, "failed to send final handshake", error,))?;
    let channel = handshake
        .finish()
        .map_err(|error| cli_err!(SecureChannel, "failed to establish secure channel", error,))?;
    debug!("secure channel established");
    Ok((transport, channel))
}

/// Selects the interactive chat REPL's pending record.
///
/// The default is session-specific so separate chats do not block each other.
/// An explicit override intentionally shares the caller-selected record with
/// one-shot commands; it is never automatically abandoned by the REPL.
fn chat_pending_store(
    pending_store: &PendingStore,
    pending_file_override: Option<&PathBuf>,
    pending_path: &Path,
    session_id: SessionId,
) -> PendingStore {
    pending_file_override.map_or_else(
        || PendingStore::new(chat_pending_path(pending_path, session_id)),
        |_| pending_store.clone(),
    )
}

/// Derives the interactive chat REPL's own pending-record path from the
/// default one-shot pending path, keyed by session id.
fn chat_pending_path(pending_path: &Path, session_id: SessionId) -> PathBuf {
    let parent = pending_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    parent.join(format!("pending-chat-{}.json", session_id.into_uuid()))
}

fn parse_execution_environment(values: Vec<String>) -> Result<BTreeMap<String, String>, Error> {
    let mut environment = BTreeMap::new();
    for value in values {
        let (key, value) = value
            .split_once('=')
            .ok_or_else(|| cli_err!(Startup, "execution environment must use KEY=VALUE"))?;
        if key.is_empty()
            || environment
                .insert(key.to_owned(), value.to_owned())
                .is_some()
        {
            return Err(cli_err!(
                Startup,
                "execution environment contains an invalid or duplicate key"
            ));
        }
    }
    Ok(environment)
}

fn parse_configured_session_id(cli_value: Option<&str>) -> Result<Option<SessionId>, Error> {
    if let Some(value) = cli_value {
        return parse_session_id(value).map(Some);
    }
    match std::env::var("TAU_SESSION_ID") {
        Ok(value) => parse_session_id(&value).map(Some),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(cli_err!(
            Startup,
            "TAU_SESSION_ID is not valid Unicode",
            error,
        )),
    }
}

fn parse_session_id(value: &str) -> Result<SessionId, Error> {
    let id =
        Id::parse(value).map_err(|error| cli_err!(Startup, "session id is not a UUID", error,))?;
    if id == Id::nil() {
        return Err(cli_err!(Startup, "session id must not be nil"));
    }
    Ok(SessionId::from_uuid(id))
}

fn parse_explicit_request_id(value: Option<&str>) -> Result<Option<RequestId>, Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    let id =
        Id::parse(value).map_err(|error| cli_err!(Startup, "request id is not a UUID", error,))?;
    if id == Id::nil() {
        return Err(cli_err!(Startup, "request id must not be nil"));
    }
    Ok(Some(RequestId::from_uuid(id)))
}

fn missing_session_id() -> Error {
    cli_err!(
        Startup,
        "--session-id or TAU_SESSION_ID is required for this command"
    )
}

fn select_replica_database(
    cli_value: Option<String>,
    environment_value: Option<String>,
    required: bool,
) -> Result<String, Error> {
    if let Some(value) = cli_value.or(environment_value) {
        if value.trim().is_empty() {
            return Err(cli_err!(Startup, "replica database must not be empty"));
        }
        return Ok(value);
    }
    if required {
        return Err(cli_err!(
            Startup,
            "status requires --replica-database or TAU_REPLICA_DATABASE"
        ));
    }
    Ok("sqlite::memory:".to_owned())
}

async fn send_frame(
    transport: &mut ClientTransport,
    channel: &mut SecureChannel,
    codec: &JsonCodec,
    frame: &protocol::Frame,
) -> Result<(), Error> {
    send_frame_until(transport, channel, codec, frame, operation_deadline()).await
}

async fn send_frame_until(
    transport: &mut ClientTransport,
    channel: &mut SecureChannel,
    codec: &JsonCodec,
    frame: &protocol::Frame,
    deadline: Instant,
) -> Result<(), Error> {
    frame
        .validate()
        .map_err(|error| cli_err!(Protocol, "protocol frame is invalid", error,))?;
    let bytes = codec
        .encode(frame)
        .map_err(|error| cli_err!(Codec, "failed to encode protocol frame", error,))?;
    let bytes = channel
        .encrypt(&bytes)
        .map_err(|error| cli_err!(SecureChannel, "failed to encrypt protocol frame", error,))?;
    debug!(kind = frame_kind(&frame.message), "sending frame to master");
    transport
        .send_until(bytes.into(), deadline)
        .await
        .inspect_err(|error| warn!(error = %error.message(), "failed to send frame to master"))
        .map_err(|error| cli_err!(Transport, "failed to send protocol frame", error,))
}

fn frame_kind(message: &Message) -> &'static str {
    match message {
        Message::ToolApprovalRequest(_) => "tool-approval-request",
        Message::ToolApprovalList(_) => "tool-approval-list",
        Message::ToolApprovalResolved(_) => "tool-approval-resolved",
        Message::WorkspaceInspection(_) => "workspace-inspection",
        Message::WorkspaceResult(_) => "workspace-result",
        Message::WorkspaceArtifact(_) => "workspace-artifact",
        Message::Command(_) => "command",
        Message::CommandEvent(_) => "command-event",
        Message::Pairing(_) => "pairing",
        Message::Event(_) => "event",
        Message::ExecutionResponse(_) => "execution-response",
        Message::Resume(_) => "resume",
        Message::Sync(_) => "sync",
        Message::SessionList(_) => "session-list",
        Message::ModelProfileList(_) => "model-profile-list",
        Message::ChatResponse(_) => "chat-response",
        Message::ChatResponseChunk(_) => "chat-response-chunk",
        Message::QueueAccepted(_) => "queue-accepted",
        Message::QueueSnapshot(_) => "queue-snapshot",
        Message::QueueChanged(_) => "queue-changed",
        Message::ResumeQueue(_) => "resume-queue",
        Message::QueueSync(_) => "queue-sync",
        Message::QueueItemDetail(_) => "queue-item-detail",
        Message::Error { .. } => "error",
    }
}

trait ResumePageExchange {
    fn exchange<'a>(
        &'a mut self,
        frame: protocol::Frame,
    ) -> Pin<Box<dyn Future<Output = Result<protocol::Frame, Error>> + 'a>>;
}

struct TransportResumeExchange<'a> {
    transport: &'a mut ClientTransport,
    channel: &'a mut SecureChannel,
    codec: &'a JsonCodec,
    deadline: Instant,
}

impl ResumePageExchange for TransportResumeExchange<'_> {
    fn exchange<'a>(
        &'a mut self,
        frame: protocol::Frame,
    ) -> Pin<Box<dyn Future<Output = Result<protocol::Frame, Error>> + 'a>> {
        let deadline = self.deadline;
        Box::pin(async move {
            send_frame_until(self.transport, self.channel, self.codec, &frame, deadline).await?;
            loop {
                let response =
                    receive_frame_until(self.transport, self.channel, self.codec, deadline).await?;
                if let Message::ToolApprovalRequest(request) = &response.message {
                    print_approval_request(request, SessionId::from_uuid(request.session_id));
                    continue;
                }
                return Ok(response);
            }
        })
    }
}

async fn resume_until_complete<S>(
    client: &mut Client<S>,
    exchange: &mut impl ResumePageExchange,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    loop {
        let previous_cursor = client.cursor();
        let frame = exchange
            .exchange(client.resume_frame(RequestId::new().map_err(id_error)?))
            .await?;
        let Message::Sync(response) = frame.message else {
            return Err(cli_err!(Protocol, "master did not return a sync response"));
        };
        let complete = response.complete;
        client
            .apply_sync(response)
            .await
            .map_err(|error| cli_err!(Protocol, "master sent an invalid sync response", error,))?;
        if complete {
            return Ok(());
        }
        if client.cursor() == previous_cursor {
            return Err(cli_err!(
                Protocol,
                "master returned an incomplete sync page without progress"
            ));
        }
    }
}

async fn resume_queue_until_complete<S>(
    client: &mut Client<S>,
    exchange: &mut impl ResumePageExchange,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    loop {
        let previous = client.queue().cursor();
        let frame = exchange
            .exchange(client.resume_queue_frame(RequestId::new().map_err(id_error)?, 128))
            .await?;
        let Message::QueueSync(response) = frame.message else {
            return Err(cli_err!(
                Protocol,
                "master did not return a queue sync response"
            ));
        };
        let snapshot_required = response.snapshot_required;
        let has_more = response.has_more;
        client.apply_queue_sync(response).map_err(|error| {
            cli_err!(
                Protocol,
                "master sent an invalid queue sync response",
                error
            )
        })?;
        if snapshot_required {
            let mut after = None;
            loop {
                let request_id = RequestId::new().map_err(id_error)?;
                let frame = exchange
                    .exchange(protocol::Frame::new(Message::Command(
                        protocol::Command::ListQueue {
                            request_id: request_id.into(),
                            after,
                            page_items: 128,
                        },
                    )))
                    .await?;
                let Message::QueueSnapshot(snapshot) = frame.message else {
                    return Err(cli_err!(Protocol, "master did not return a queue snapshot"));
                };
                if RequestId::from(snapshot.request_id) != request_id {
                    return Err(cli_err!(
                        Protocol,
                        "queue snapshot request id does not match"
                    ));
                }
                let has_more = snapshot.has_more;
                after = snapshot.items.last().map(|item| item.item_id);
                client.apply_queue_snapshot(snapshot).map_err(|error| {
                    cli_err!(Protocol, "master sent an invalid queue snapshot", error)
                })?;
                if !has_more {
                    return Ok(());
                }
                if after.is_none() {
                    return Err(cli_err!(
                        Protocol,
                        "master returned an empty incomplete queue snapshot"
                    ));
                }
            }
        }
        if !has_more {
            return Ok(());
        }
        if client.queue().cursor() == previous {
            return Err(cli_err!(
                Protocol,
                "master returned an incomplete queue page without progress"
            ));
        }
    }
}

fn correlated_queue_accepted(
    frame: protocol::Frame,
    request_id: RequestId,
) -> Result<protocol::QueueAcceptedResponse, Error> {
    let Message::QueueAccepted(response) = frame.message else {
        return Err(cli_err!(
            Protocol,
            "master did not return a queue acceptance"
        ));
    };
    if response.request_id.map(RequestId::from) != Some(request_id) {
        return Err(cli_err!(
            Protocol,
            "queue acceptance request id does not match"
        ));
    }
    Ok(response)
}

#[expect(
    clippy::too_many_arguments,
    reason = "one-shot dispatch owns the independently borrowed transport and pending store"
)]
async fn run_queue_command<S>(
    client: &mut Client<S>,
    transport: &mut ClientTransport,
    channel: &mut SecureChannel,
    codec: &JsonCodec,
    pending: &PendingStore,
    command_name: &str,
    command: QueueCommand,
    explicit_request_id: Option<RequestId>,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let request_id = explicit_request_id.unwrap_or(RequestId::new().map_err(id_error)?);
    let (frame, mutating) = match command {
        QueueCommand::List { after, page_items } => (
            protocol::Frame::new(Message::Command(protocol::Command::ListQueue {
                request_id: request_id.into(),
                after: after.as_deref().map(parse_queue_item_id).transpose()?,
                page_items,
            })),
            false,
        ),
        QueueCommand::Watch { page_items: _ } => {
            let mut exchange = TransportResumeExchange {
                transport,
                channel,
                codec,
                deadline: operation_deadline(),
            };
            resume_queue_until_complete(client, &mut exchange).await?;
            println!("watching queue updates; press Ctrl-C to stop");
            loop {
                let frame = receive_frame(transport, channel, codec).await?;
                if let Message::QueueChanged(change) = frame.message {
                    client
                        .apply_queue_change(change.clone())
                        .map_err(|error| cli_err!(Protocol, "queue update is invalid", error))?;
                    QueueOutput::changed(command_name, &change)?;
                }
            }
        }
        QueueCommand::Move {
            item_id,
            expected_queue_revision,
            expected_item_revision,
            position,
            ..
        } => (
            protocol::Frame::new(Message::Command(protocol::Command::MoveQueueItem {
                request_id: request_id.into(),
                item_id: parse_queue_item_id(&item_id)?,
                expected_queue_revision,
                expected_item_revision,
                position,
            })),
            true,
        ),
        QueueCommand::ReplaceMessage {
            item_id,
            expected_queue_revision,
            expected_item_revision,
            content,
            ..
        } => (
            protocol::Frame::new(Message::Command(protocol::Command::ReplaceQueueItem {
                request_id: request_id.into(),
                item_id: parse_queue_item_id(&item_id)?,
                expected_queue_revision,
                expected_item_revision,
                payload: protocol::WireQueueItemPayload::Message { content },
            })),
            true,
        ),
        QueueCommand::ReplaceExecute {
            item_id,
            expected_queue_revision,
            expected_item_revision,
            workspace,
            revision,
            directory,
            environment,
            timeout_ms,
            output_limit,
            mut argv,
            ..
        } => {
            if argv.is_empty() {
                return Err(cli_err!(Startup, "replace-execute requires a program"));
            }
            let program = argv.remove(0);
            (
                protocol::Frame::new(Message::Command(protocol::Command::ReplaceQueueItem {
                    request_id: request_id.into(),
                    item_id: parse_queue_item_id(&item_id)?,
                    expected_queue_revision,
                    expected_item_revision,
                    payload: protocol::WireQueueItemPayload::Execute {
                        workspace,
                        revision,
                        program,
                        arguments: argv,
                        directory,
                        environment: parse_execution_environment(environment)?,
                        timeout_ms,
                        output_limit,
                    },
                })),
                true,
            )
        }
        QueueCommand::Cancel {
            item_id,
            expected_queue_revision,
            expected_item_revision,
            ..
        } => (
            protocol::Frame::new(Message::Command(protocol::Command::CancelQueueItem {
                request_id: request_id.into(),
                item_id: parse_queue_item_id(&item_id)?,
                expected_queue_revision,
                expected_item_revision,
            })),
            true,
        ),
    };
    let identity = command_identity(frame.clone())?;
    let request_id = if mutating {
        pending.acquire(identity, Some(request_id)).await?
    } else {
        request_id
    };
    let frame = queue_frame_with_request_id(frame, request_id)?;
    send_frame(transport, channel, codec, &frame).await?;
    let response =
        receive_correlated_queue_frame(client, transport, channel, codec, request_id).await?;
    match response.message {
        Message::QueueSnapshot(snapshot) => {
            if snapshot.request_id != request_id.into() {
                return Err(cli_err!(
                    Protocol,
                    "queue snapshot request id does not match"
                ));
            }
            client
                .apply_queue_snapshot(snapshot)
                .map_err(|error| cli_err!(Protocol, "queue snapshot is invalid", error))?;
            QueueOutput::snapshot(command_name, request_id, client.queue())?;
        }
        Message::QueueChanged(change) => {
            if change.request_id.map(RequestId::from) != Some(request_id) {
                return Err(cli_err!(Protocol, "queue change request id does not match"));
            }
            client
                .apply_queue_change(change.clone())
                .map_err(|error| cli_err!(Protocol, "queue change is invalid", error))?;
            QueueOutput::changed(command_name, &change)?;
        }
        _ => {
            return Err(cli_err!(
                Protocol,
                "master returned an unexpected queue response"
            ));
        }
    }
    if mutating {
        pending.clear(request_id, identity).await?;
    }
    Ok(())
}

fn queue_frame_with_request_id(
    frame: protocol::Frame,
    request_id: RequestId,
) -> Result<protocol::Frame, Error> {
    let Message::Command(command) = frame.message else {
        return Err(cli_err!(Protocol, "queue command frame is invalid"));
    };
    let command = match command {
        protocol::Command::MoveQueueItem {
            item_id,
            expected_queue_revision,
            expected_item_revision,
            position,
            ..
        } => protocol::Command::MoveQueueItem {
            request_id: request_id.into(),
            item_id,
            expected_queue_revision,
            expected_item_revision,
            position,
        },
        protocol::Command::ReplaceQueueItem {
            item_id,
            expected_queue_revision,
            expected_item_revision,
            payload,
            ..
        } => protocol::Command::ReplaceQueueItem {
            request_id: request_id.into(),
            item_id,
            expected_queue_revision,
            expected_item_revision,
            payload,
        },
        protocol::Command::CancelQueueItem {
            item_id,
            expected_queue_revision,
            expected_item_revision,
            ..
        } => protocol::Command::CancelQueueItem {
            request_id: request_id.into(),
            item_id,
            expected_queue_revision,
            expected_item_revision,
        },
        protocol::Command::ListQueue {
            after, page_items, ..
        } => protocol::Command::ListQueue {
            request_id: request_id.into(),
            after,
            page_items,
        },
        _ => return Err(cli_err!(Protocol, "unsupported queue command frame")),
    };
    Ok(protocol::Frame::new(Message::Command(command)))
}

async fn receive_correlated_queue_frame<S>(
    client: &mut Client<S>,
    transport: &mut ClientTransport,
    channel: &mut SecureChannel,
    codec: &JsonCodec,
    request_id: RequestId,
) -> Result<protocol::Frame, Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    loop {
        let frame = receive_frame(transport, channel, codec).await?;
        if let Message::QueueChanged(change) = &frame.message {
            client
                .apply_queue_change(change.clone())
                .map_err(|error| cli_err!(Protocol, "queue update is invalid", error))?;
            continue;
        }
        let correlated = match &frame.message {
            Message::QueueAccepted(response) => response.request_id.map(RequestId::from),
            Message::QueueSnapshot(response) => Some(RequestId::from(response.request_id)),
            Message::QueueSync(response) => Some(RequestId::from(response.request_id)),
            Message::Error { request_id, .. } => request_id.map(RequestId::from),
            _ => None,
        };
        if correlated.is_some() && correlated != Some(request_id) {
            return Err(cli_err!(
                Protocol,
                "master returned a response for another request"
            ));
        }
        return Ok(frame);
    }
}

fn parse_queue_item_id(value: &str) -> Result<Id, Error> {
    value
        .parse()
        .map_err(|error| cli_err!(Startup, "queue item id is invalid", error))
}

fn id_error(error: id_base::IdError) -> Error {
    cli_err!(Entropy, "failed to generate request identifier", error,)
}

fn decode_hex_key(encoded: &str) -> Result<Vec<u8>, Error> {
    if encoded.len() != protocol::NOISE_STATIC_KEY_LENGTH * 2 {
        return Err(cli_err!(
            Pairing,
            "TAU_MASTER_STATIC_KEY must contain 64 hexadecimal characters"
        ));
    }
    let mut key = Vec::with_capacity(protocol::NOISE_STATIC_KEY_LENGTH);
    for pair in encoded.as_bytes().chunks_exact(2) {
        let high = pair.first().copied().and_then(hex_digit).ok_or_else(|| {
            cli_err!(
                Pairing,
                "TAU_MASTER_STATIC_KEY must contain hexadecimal characters"
            )
        })?;
        let low = pair.get(1).copied().and_then(hex_digit).ok_or_else(|| {
            cli_err!(
                Pairing,
                "TAU_MASTER_STATIC_KEY must contain hexadecimal characters"
            )
        })?;
        key.push((high << 4) | low);
    }
    Ok(key)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

async fn receive_frame(
    transport: &mut ClientTransport,
    channel: &mut SecureChannel,
    codec: &JsonCodec,
) -> Result<protocol::Frame, Error> {
    receive_frame_until(transport, channel, codec, operation_deadline()).await
}

async fn receive_frame_until(
    transport: &mut ClientTransport,
    channel: &mut SecureChannel,
    codec: &JsonCodec,
    deadline: Instant,
) -> Result<protocol::Frame, Error> {
    debug!(
        timeout_ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis(),
        "waiting for a frame from master"
    );
    let bytes = transport
        .recv_until(deadline)
        .await
        .inspect_err(|error| {
            warn!(error = %error.message(), "failed to receive frame from master");
        })
        .map_err(|error| cli_err!(Transport, "failed to receive protocol frame", error,))?
        .ok_or_else(|| cli_err!(Transport, "master closed the connection"))?;
    let bytes = channel
        .decrypt(&bytes)
        .map_err(|error| cli_err!(SecureChannel, "failed to decrypt protocol frame", error,))?;
    let frame = codec
        .decode_frame(&bytes)
        .map_err(|error| cli_err!(Codec, "failed to decode protocol frame", error,))?;
    debug!(
        kind = frame_kind(&frame.message),
        "received frame from master"
    );
    Ok(frame)
}

/// A source of incoming protocol frames for one chat turn's reply.
///
/// Exists so [`receive_chat_frames_until_terminal`] can be driven by a fake
/// frame sequence in tests instead of a live [`ClientTransport`].
#[cfg(test)]
trait ChatFrameSource {
    fn recv_frame<'a>(
        &'a mut self,
    ) -> Pin<Box<dyn Future<Output = Result<protocol::Frame, Error>> + 'a>>;
}

/// Reads frames for one chat turn, printing+flushing each
/// [`Message::ChatResponseChunk`]'s delta incrementally to `output` as it
/// arrives, until a terminal frame (anything else — ordinarily
/// [`Message::ChatResponse`] or [`Message::Error`]) arrives. That terminal
/// frame is returned unhandled for the caller's existing
/// correlation/replica-apply logic; this function only owns the loop leading
/// up to it, not the terminal frame's own handling.
///
/// Returns the terminal frame and whether any chunk was printed, so the
/// caller knows whether the content was already rendered incrementally.
#[cfg(test)]
async fn receive_chat_frames_until_terminal(
    source: &mut impl ChatFrameSource,
    output: &mut impl Write,
    request_id: RequestId,
    session_id: SessionId,
) -> Result<(protocol::Frame, bool), Error> {
    let mut streamed_any = false;
    loop {
        let frame = source.recv_frame().await?;
        let Message::ChatResponseChunk(chunk) = &frame.message else {
            return Ok((frame, streamed_any));
        };
        if RequestId::from(chunk.request_id) != request_id {
            return Err(cli_err!(
                Protocol,
                "master returned a chunk for another request"
            ));
        }
        if SessionId::from(chunk.session_id) != session_id {
            return Err(cli_err!(
                Protocol,
                "master returned a chunk for another session"
            ));
        }
        write!(output, "{}", chunk.delta)
            .and_then(|()| output.flush())
            .map_err(|error| cli_err!(Output, "failed to write chat output", error,))?;
        streamed_any = true;
    }
}

async fn load_key_material(
    key_store: Arc<dyn KeyStore>,
) -> Result<
    (
        Arc<dyn KeyStore>,
        secure_channel::re_exports::NoiseKeyPair,
        Option<DeviceCredential>,
    ),
    Error,
> {
    tokio::task::spawn_blocking(move || {
        let identity = key_store
            .load_or_create_identity("client")
            .map_err(|error| cli_err!(KeyStore, "failed to load client identity", error,))?;
        let credential = key_store
            .load_device_credential("client")
            .map_err(|error| cli_err!(KeyStore, "failed to load device credential", error,))?;
        Ok((key_store, identity, credential))
    })
    .await
    .map_err(|error| cli_err!(KeyStore, "key-store blocking task failed", error,))?
}

async fn save_device_credential(
    key_store: &Arc<dyn KeyStore>,
    credential: DeviceCredential,
) -> Result<(), Error> {
    let key_store = Arc::clone(key_store);
    tokio::task::spawn_blocking(move || {
        key_store
            .save_device_credential("client", &credential)
            .map_err(|error| cli_err!(KeyStore, "failed to persist device credential", error,))
    })
    .await
    .map_err(|error| cli_err!(KeyStore, "key-store blocking task failed", error,))?
}

fn select_key_store(
    cli_backend: Option<CredentialBackend>,
    cli_path: Option<std::path::PathBuf>,
) -> Result<Arc<dyn KeyStore>, Error> {
    let environment_backend = match std::env::var("TAU_CREDENTIAL_BACKEND") {
        Ok(value) if value == "filesystem" => Some(CredentialBackend::Filesystem),
        Ok(value) if value == "native" => Some(CredentialBackend::Native),
        Ok(_) => {
            return Err(cli_err!(
                Startup,
                "TAU_CREDENTIAL_BACKEND must be filesystem or native"
            ));
        }
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => {
            return Err(cli_err!(
                Startup,
                "TAU_CREDENTIAL_BACKEND is not valid Unicode",
                error,
            ));
        }
    };
    let environment_path = std::env::var_os("TAU_KEY_STORE").map(std::path::PathBuf::from);
    let backend = cli_backend
        .or(environment_backend)
        .or_else(|| {
            if cli_path.is_some() || environment_path.is_some() {
                Some(CredentialBackend::Filesystem)
            } else {
                None
            }
        })
        .unwrap_or_else(CredentialBackend::platform_default);
    let path = cli_path.or(environment_path);
    instantiate_key_store(backend, path)
}

fn instantiate_key_store(
    backend: CredentialBackend,
    path: Option<std::path::PathBuf>,
) -> Result<Arc<dyn KeyStore>, Error> {
    match backend {
        CredentialBackend::Filesystem => Ok(Arc::new(FileKeyStore::new(
            path.unwrap_or_else(|| ".tau/keys".into()),
        ))),
        CredentialBackend::Native => {
            if path.is_some() {
                return Err(cli_err!(
                    Startup,
                    "a key-store path cannot be used with native credentials"
                ));
            }
            OsKeyStore::new()
                .map(|store| Arc::new(store) as Arc<dyn KeyStore>)
                .map_err(|error| {
                    cli_err!(
                        KeyStore,
                        "native credential storage is unavailable on this platform",
                        error,
                    )
                })
        }
    }
}

fn main() -> std::process::ExitCode {
    process_base::init_tracing(0);
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let _print_result = error.print();
            return std::process::ExitCode::from(2);
        }
    };
    let command = cli.command.name();
    let mut context = FailureContext::default();
    let result = process_base::block_on(run(cli, &mut context))
        .map_err(|error| cli_err!(Startup, "client runtime must start", error,))
        .and_then(|result| result);
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            if Output::failure(
                command,
                context.request_id,
                context.session_id,
                error.message(),
            )
            .write()
            .is_err()
            {
                eprintln!("tau: {}", error.message());
            }
            std::process::ExitCode::FAILURE
        }
    }
}

fn operation_deadline() -> Instant {
    Instant::now()
        .checked_add(IO_TIMEOUT)
        .unwrap_or_else(Instant::now)
}

fn command_identity(frame: protocol::Frame) -> Result<CommandIdentity, Error> {
    match frame.message {
        Message::Command(command) => Ok(command.identity()),
        _ => Err(cli_err!(
            Protocol,
            "command builder returned a non-command frame"
        )),
    }
}

fn write_client_output<S>(
    command: &str,
    request_id: Option<RequestId>,
    client: &Client<S>,
    outcome: &str,
    content: Option<&str>,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let snapshot = client.snapshot();
    Output::success(
        command,
        request_id,
        client.session_id(),
        outcome,
        content,
        snapshot.event_count(),
        snapshot.status() == replica::ReplicaStatus::Completed,
    )
    .write()
}

async fn close_transport(transport: &mut ClientTransport) -> Result<(), Error> {
    transport
        .close_until(operation_deadline())
        .await
        .map_err(|error| cli_err!(Transport, "failed to close the master connection", error,))
}

fn correlated_command_event(
    frame: protocol::Frame,
    request_id: RequestId,
) -> Result<protocol::CommandEventResponse, Error> {
    frame
        .validate()
        .map_err(|error| cli_err!(Protocol, "master sent an invalid response", error,))?;
    match frame.message {
        Message::CommandEvent(response) => {
            if RequestId::from(response.request_id) != request_id {
                return Err(cli_err!(
                    Protocol,
                    "master returned a response for another request",
                ));
            }
            Ok(response)
        }
        Message::Error {
            request_id: response_id,
            error,
        } => {
            if let Some(response_id) = response_id
                && RequestId::from(response_id) != request_id
            {
                return Err(cli_err!(
                    Protocol,
                    "master returned an error for another request",
                ));
            }
            Err(cli_err!(Protocol, error.message))
        }
        _ => Err(cli_err!(Protocol, "master returned an unexpected response")),
    }
}

#[cfg(test)]
fn correlated_chat_response(
    frame: protocol::Frame,
    request_id: RequestId,
    session_id: SessionId,
) -> Result<ChatResponse, Error> {
    frame
        .validate()
        .map_err(|error| cli_err!(Protocol, "master sent an invalid response", error,))?;
    match frame.message {
        Message::ChatResponse(response) => {
            if RequestId::from(response.request_id) != request_id {
                return Err(cli_err!(
                    Protocol,
                    "master returned a response for another request"
                ));
            }
            if SessionId::from(response.session_id) != session_id {
                return Err(cli_err!(
                    Protocol,
                    "master returned a response for another session"
                ));
            }
            Ok(response)
        }
        Message::Error {
            request_id: response_id,
            error,
        } => {
            if let Some(response_id) = response_id
                && RequestId::from(response_id) != request_id
            {
                return Err(cli_err!(
                    Protocol,
                    "master returned an error for another request"
                ));
            }
            Err(cli_err!(Protocol, error.message))
        }
        Message::ToolApprovalRequest(_)
        | Message::ToolApprovalList(_)
        | Message::ToolApprovalResolved(_)
        | Message::WorkspaceInspection(_)
        | Message::WorkspaceResult(_)
        | Message::WorkspaceArtifact(_)
        | Message::Command(_)
        | Message::Pairing(_)
        | Message::Event(_)
        | Message::CommandEvent(_)
        | Message::ChatResponseChunk(_)
        | Message::ExecutionResponse(_)
        | Message::Resume(_)
        | Message::Sync(_)
        | Message::SessionList(_)
        | Message::ModelProfileList(_)
        | Message::QueueAccepted(_)
        | Message::QueueSnapshot(_)
        | Message::QueueChanged(_)
        | Message::ResumeQueue(_)
        | Message::QueueSync(_)
        | Message::QueueItemDetail(_) => {
            Err(cli_err!(Protocol, "master returned an unexpected response"))
        }
    }
}

/// Validates a model-profile list response and confirms it belongs to this
/// request and chat session.
fn correlated_model_profile_list(
    frame: protocol::Frame,
    request_id: RequestId,
    session_id: SessionId,
) -> Result<protocol::ModelProfileListResponse, Error> {
    frame
        .validate()
        .map_err(|error| cli_err!(Protocol, "master sent an invalid response", error,))?;
    match frame.message {
        Message::ModelProfileList(response) => {
            if RequestId::from(response.request_id) != request_id {
                return Err(cli_err!(
                    Protocol,
                    "master returned a response for another request",
                ));
            }
            if SessionId::from(response.session_id) != session_id {
                return Err(cli_err!(
                    Protocol,
                    "master returned a response for another session",
                ));
            }
            Ok(response)
        }
        Message::Error {
            request_id: response_id,
            error,
        } => {
            if let Some(response_id) = response_id
                && RequestId::from(response_id) != request_id
            {
                return Err(cli_err!(
                    Protocol,
                    "master returned an error for another request",
                ));
            }
            Err(cli_err!(Protocol, error.message))
        }
        _ => Err(cli_err!(Protocol, "master returned an unexpected response")),
    }
}

/// Parameters needed to re-establish a dropped chat connection.
///
/// Bundled so `run_interactive_chat` and `reconnect_chat_session` stay under
/// clippy's argument-count limit.
struct ChatReconnectConfig<'a> {
    master_url: &'a str,
    identity: &'a secure_channel::re_exports::NoiseKeyPair,
    expected_master_key: &'a [u8],
}

/// The live connection and replica state a chat command acts on.
///
/// Bundled so the growing set of chat commands (plain messages, `/status`,
/// `/checkpoint`, ...) stay under clippy's argument-count limit instead of
/// each threading client/transport/channel/codec/pending-store separately.
struct ChatSession<'a, S> {
    client: &'a mut Client<S>,
    transport: &'a mut ClientTransport,
    channel: &'a mut SecureChannel,
    codec: &'a JsonCodec,
    pending_store: &'a PendingStore,
    session_id: SessionId,
}

/// Owns normal REPL input without retaining a read-ahead buffer.  Secret entry
/// uses `rpassword` on the same stdin device, so keeping a `BufReader` alive
/// here could otherwise retain a pasted secret and later submit it as chat.
#[derive(Default)]
struct ChatLines {
    pending: Option<tokio::task::JoinHandle<std::io::Result<Option<String>>>>,
}

impl ChatLines {
    async fn next_line(&mut self) -> std::io::Result<Option<String>> {
        // Preserve the same blocking reader when a notification wins select!,
        // so approval prompts cannot create competing stdin reads or lose a line.
        let task = self.pending.get_or_insert_with(|| {
            tokio::task::spawn_blocking(|| {
                use std::io::BufRead;
                let mut value = String::new();
                let read = std::io::stdin().lock().read_line(&mut value)?;
                if read == 0 { Ok(None) } else { Ok(Some(value)) }
            })
        });
        let result = task
            .await
            .map_err(|error| std::io::Error::other(format!("chat input task failed: {error}")));
        self.pending.take();
        result?
    }
}

/// One line of chat input's effect on the prompt loop.
enum LoopSignal {
    Continue,
    Exit,
}

/// `(name, args hint, one-line description)` for every `/`-prefixed chat
/// command; backs `/help` and documents `process_chat_line`'s dispatch.
const CHAT_COMMANDS: &[(&str, &str, &str)] = &[
    ("approvals", "", "list pending tool approvals"),
    (
        "checkpoints",
        "",
        "list checkpoint labels and event sequences",
    ),
    (
        "approve",
        "<approval-id> <tool-call-id>",
        "approve the exact displayed call",
    ),
    (
        "deny",
        "<approval-id> <tool-call-id>",
        "deny the exact displayed call",
    ),
    ("workspace", "", "review retained changed files and diff"),
    ("commit", "<message>", "explicitly commit retained changes"),
    ("apply", "", "apply committed changes, preserving conflicts"),
    (
        "output",
        "<artifact-path>",
        "read bounded retained command output",
    ),
    ("cleanup", "", "remove an unchanged workspace"),
    ("help", "", "list available commands"),
    ("exit", "", "leave the chat session (alias: /quit)"),
    ("clear", "", "clear the terminal screen"),
    ("status", "", "show local session status"),
    ("sessions", "", "list sessions known to the master"),
    (
        "model",
        "[alias] | add openrouter <alias> <model>",
        "list, configure, or select a model profile",
    ),
    ("resume", "", "force a resync with the master now"),
    ("checkpoint", "<label>", "create a labeled checkpoint"),
    (
        "complete",
        "confirm",
        "complete the session; irreversible, requires confirm",
    ),
    ("reconnect", "", "force a fresh reconnect to the master"),
    (
        "exec",
        "<workspace> <revision> <program> [args...]",
        "run a command in an isolated worktree",
    ),
    (
        "abandon",
        "confirm",
        "discard an uncertain pending command after deliberate reconciliation",
    ),
    (
        "queue",
        "list | show <item> | move <item> <queue-rev> <item-rev> <position> | replace <item> <queue-rev> <item-rev> <text> | cancel <item> <queue-rev> <item-rev>",
        "inspect and edit the master-wide command queue",
    ),
];

async fn run_interactive_chat<S>(
    client: &mut Client<S>,
    transport: &mut ClientTransport,
    channel: &mut SecureChannel,
    codec: &JsonCodec,
    pending_store: &PendingStore,
    session_id: SessionId,
    reconnect_config: &ChatReconnectConfig<'_>,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    use std::io::Write;

    info!(session_id = %session_id, "chat session ready");
    println!(
        "connected to session {}; type a message and press enter, /help for commands",
        session_id.into_uuid()
    );

    let mut ctx = ChatSession {
        client,
        transport,
        channel,
        codec,
        pending_store,
        session_id,
    };
    let mut lines = ChatLines::default();
    loop {
        print!("> ");
        std::io::stdout()
            .flush()
            .map_err(|error| cli_err!(Output, "failed to flush chat prompt", error,))?;
        let line = tokio::select! {
            line = lines.next_line() => line.map_err(|error| cli_err!(Output, "failed to read chat input", error,))?,
            frame = receive_frame(ctx.transport, ctx.channel, ctx.codec) => {
                let frame = frame?;
                match frame.message {
                    Message::ToolApprovalRequest(request) => {print_approval_request(&request,ctx.session_id);continue;}
                    Message::QueueChanged(change) => {
                        ctx.client.apply_queue_change(change.clone()).map_err(|error| cli_err!(Protocol, "queue update is invalid", error))?;
                        print_queue_notification(&change);
                        continue;
                    }
                    _ => return Err(cli_err!(Protocol, "master sent an unexpected unsolicited response")),
                }
            }
        };
        let Some(line) = line else {
            break;
        };
        let content = line.trim();
        if content.is_empty() {
            continue;
        }

        match process_chat_line(&mut ctx, &mut lines, reconnect_config, content).await {
            Ok(LoopSignal::Continue) => {}
            Ok(LoopSignal::Exit) => break,
            Err(error) => {
                println!("[not confirmed: {}]", error.message());
                if matches!(
                    error.kind(),
                    ErrorKind::Transport | ErrorKind::SecureChannel
                ) && !reconnect_chat_session(&mut lines, &mut ctx, reconnect_config).await?
                {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Splits a slash command's text (without the leading `/`) into its name and
/// trimmed remainder, e.g. `"checkpoint ready"` -> `("checkpoint", "ready")`.
fn split_slash_command(command_line: &str) -> (&str, &str) {
    let (name, rest) = command_line
        .split_once(char::is_whitespace)
        .unwrap_or((command_line, ""));
    (name, rest.trim())
}

/// Dispatches one line of chat input: a `/`-prefixed command, or a plain
/// message. Slash commands that fail return `Err` the same way a failed
/// message turn does, so the caller's single reconnect-on-transport-error
/// path in `run_interactive_chat` covers both.
async fn process_chat_line<S>(
    ctx: &mut ChatSession<'_, S>,
    lines: &mut ChatLines,
    reconnect_config: &ChatReconnectConfig<'_>,
    content: &str,
) -> Result<LoopSignal, Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let Some(command_line) = content.strip_prefix('/') else {
        // Printing (incremental chunks, or the full content as a fallback)
        // happens inside `run_chat_turn` itself, since only it knows whether
        // any chunks streamed in before the terminal response arrived.
        run_chat_turn(ctx, content).await?;
        return Ok(LoopSignal::Continue);
    };
    let (name, rest) = split_slash_command(command_line);
    match name {
        "approvals" | "approve" | "deny" | "workspace" | "commit" | "apply" | "output"
        | "cleanup" => {
            chat_workflow(ctx, name, rest).await?;
            Ok(LoopSignal::Continue)
        }
        "exit" | "quit" => Ok(LoopSignal::Exit),
        "help" => {
            chat_help();
            Ok(LoopSignal::Continue)
        }
        "clear" => {
            chat_clear()?;
            Ok(LoopSignal::Continue)
        }
        "status" => {
            chat_status(ctx, reconnect_config.master_url);
            Ok(LoopSignal::Continue)
        }
        "sessions" => {
            chat_sessions(ctx).await?;
            Ok(LoopSignal::Continue)
        }
        "model" => {
            chat_model(ctx, lines, rest).await?;
            Ok(LoopSignal::Continue)
        }
        "resume" => {
            chat_resume(ctx).await?;
            Ok(LoopSignal::Continue)
        }
        "checkpoints" => {
            chat_resume(ctx).await?;
            for checkpoint in ctx.client.snapshot().checkpoints() {
                println!("{}: {}", checkpoint.sequence(), checkpoint.label());
            }
            Ok(LoopSignal::Continue)
        }
        "checkpoint" => {
            chat_checkpoint(ctx, rest).await?;
            Ok(LoopSignal::Continue)
        }
        "complete" => {
            chat_complete(ctx, rest == "confirm").await?;
            Ok(LoopSignal::Continue)
        }
        "reconnect" => {
            if reconnect_chat_session(lines, ctx, reconnect_config).await? {
                Ok(LoopSignal::Continue)
            } else {
                Ok(LoopSignal::Exit)
            }
        }
        "exec" => {
            chat_exec(ctx, rest).await?;
            Ok(LoopSignal::Continue)
        }
        "abandon" => {
            chat_abandon(ctx.pending_store, rest == "confirm").await?;
            Ok(LoopSignal::Continue)
        }
        "queue" => {
            chat_queue(ctx, rest).await?;
            Ok(LoopSignal::Continue)
        }
        other => {
            println!("[unknown command /{other}; try /help]");
            Ok(LoopSignal::Continue)
        }
    }
}

fn chat_help() {
    println!("available commands:");
    for (name, args, description) in CHAT_COMMANDS {
        if args.is_empty() {
            println!("  /{name} — {description}");
        } else {
            println!("  /{name} {args} — {description}");
        }
    }
}

async fn chat_abandon(pending_store: &PendingStore, confirmed: bool) -> Result<(), Error> {
    if !confirmed {
        println!(
            "[abandonment discards an uncertain command's retry identity; run /abandon confirm to proceed]"
        );
        return Ok(());
    }
    if pending_store.clear_stale().await? {
        println!("[discarded the uncertain pending command]");
    } else {
        println!("[no pending command to discard]");
    }
    Ok(())
}

fn chat_clear() -> Result<(), Error> {
    use std::io::Write;
    print!("\x1b[2J\x1b[H");
    std::io::stdout()
        .flush()
        .map_err(|error| cli_err!(Output, "failed to clear the terminal", error,))
}

async fn chat_queue<S>(ctx: &mut ChatSession<'_, S>, command: &str) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let mut parts = command.split_whitespace();
    match parts.next().unwrap_or("list") {
        "list" => {
            let mut exchange = TransportResumeExchange {
                transport: ctx.transport,
                channel: ctx.channel,
                codec: ctx.codec,
                deadline: operation_deadline(),
            };
            resume_queue_until_complete(ctx.client, &mut exchange).await?;
            QueueOutput::snapshot(
                "chat_queue_list",
                RequestId::new().map_err(id_error)?,
                ctx.client.queue(),
            )
        }
        "show" => {
            let item_id = parts
                .next()
                .ok_or_else(|| cli_err!(Protocol, "usage: /queue show <item>"))?;
            if parts.next().is_some() {
                return Err(cli_err!(Protocol, "usage: /queue show <item>"));
            }
            let request_id = RequestId::new().map_err(id_error)?;
            let command = protocol::Command::GetQueueItem {
                request_id: request_id.into(),
                item_id: parse_queue_item_id(item_id)?,
            };
            send_frame(
                ctx.transport,
                ctx.channel,
                ctx.codec,
                &protocol::Frame::new(Message::Command(command)),
            )
            .await?;
            let response = receive_correlated_queue_frame(
                ctx.client,
                ctx.transport,
                ctx.channel,
                ctx.codec,
                request_id,
            )
            .await?;
            let Message::QueueItemDetail(detail) = response.message else {
                return Err(cli_err!(
                    Protocol,
                    "master returned an unexpected queue detail response"
                ));
            };
            QueueOutput::detail("chat_queue_show", request_id, &detail)
        }
        "move" => {
            let item_id = queue_part(&mut parts, "item")?;
            let queue_revision = queue_number(&mut parts, "queue revision")?;
            let item_revision = queue_number(&mut parts, "item revision")?;
            let position = queue_number(&mut parts, "position")?;
            run_queue_command(
                ctx.client,
                ctx.transport,
                ctx.channel,
                ctx.codec,
                ctx.pending_store,
                "chat_queue_move",
                QueueCommand::Move {
                    item_id,
                    expected_queue_revision: queue_revision,
                    expected_item_revision: item_revision,
                    position,
                    request_id: None,
                },
                None,
            )
            .await
        }
        "replace" => {
            let item_id = queue_part(&mut parts, "item")?;
            let queue_revision = queue_number(&mut parts, "queue revision")?;
            let item_revision = queue_number(&mut parts, "item revision")?;
            let content = parts.collect::<Vec<_>>().join(" ");
            if content.is_empty() {
                return Err(cli_err!(
                    Protocol,
                    "usage: /queue replace <item> <queue-rev> <item-rev> <text>"
                ));
            }
            run_queue_command(
                ctx.client,
                ctx.transport,
                ctx.channel,
                ctx.codec,
                ctx.pending_store,
                "chat_queue_replace",
                QueueCommand::ReplaceMessage {
                    item_id,
                    expected_queue_revision: queue_revision,
                    expected_item_revision: item_revision,
                    content,
                    request_id: None,
                },
                None,
            )
            .await
        }
        "cancel" => {
            let item_id = queue_part(&mut parts, "item")?;
            let queue_revision = queue_number(&mut parts, "queue revision")?;
            let item_revision = queue_number(&mut parts, "item revision")?;
            run_queue_command(
                ctx.client,
                ctx.transport,
                ctx.channel,
                ctx.codec,
                ctx.pending_store,
                "chat_queue_cancel",
                QueueCommand::Cancel {
                    item_id,
                    expected_queue_revision: queue_revision,
                    expected_item_revision: item_revision,
                    request_id: None,
                },
                None,
            )
            .await
        }
        _ => Err(cli_err!(
            Protocol,
            "usage: /queue list|show|move|replace|cancel"
        )),
    }
}

fn queue_part<'a>(parts: &mut std::str::SplitWhitespace<'a>, _name: &str) -> Result<String, Error> {
    parts
        .next()
        .map(str::to_owned)
        .ok_or_else(|| cli_err!(Protocol, "queue command is missing {name}"))
}

fn queue_number(parts: &mut std::str::SplitWhitespace<'_>, name: &str) -> Result<u64, Error> {
    queue_part(parts, name)?
        .parse()
        .map_err(|error| cli_err!(Protocol, "queue {name} is invalid", error))
}

fn print_queue_notification(change: &protocol::QueueChangedResponse) {
    println!(
        "\\n[queue update: {} is {:?}]",
        change.item.item_id, change.item.state
    );
    if matches!(
        change.item.state,
        protocol::WireQueueItemState::Failed | protocol::WireQueueItemState::Unknown
    ) {
        println!(
            "[reconcile with /queue show {} and /resume]",
            change.item.item_id
        );
    }
}

fn chat_status<S>(ctx: &ChatSession<'_, S>, master_url: &str)
where
    S: client_core::re_exports::ReplicaStore,
{
    let snapshot = ctx.client.snapshot();
    println!("[session {}]", snapshot.session_id().into_uuid());
    println!("  status: {:?}", snapshot.status());
    println!("  master: {master_url}");
    println!(
        "  events: {} (last sequence {})",
        snapshot.event_count(),
        snapshot.last_sequence()
    );
    println!(
        "  messages: {}  assistant responses: {}  checkpoints: {}",
        snapshot.messages().len(),
        snapshot.assistant_responses().len(),
        snapshot.checkpoints().len()
    );
}

async fn chat_resume<S>(ctx: &mut ChatSession<'_, S>) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let mut resume_exchange = TransportResumeExchange {
        transport: ctx.transport,
        channel: ctx.channel,
        codec: ctx.codec,
        deadline: operation_deadline(),
    };
    debug!("synchronizing local replica on demand");
    resume_until_complete(ctx.client, &mut resume_exchange).await?;
    println!(
        "[synchronized: {} events]",
        ctx.client.snapshot().event_count()
    );
    Ok(())
}

async fn chat_checkpoint<S>(ctx: &mut ChatSession<'_, S>, label: &str) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    if label.is_empty() {
        println!("[usage: /checkpoint <label>]");
        return Ok(());
    }
    let identity = command_identity(
        ctx.client
            .create_checkpoint_command(RequestId::from_uuid(Id::nil()), label),
    )?;
    run_pending_command(ctx.pending_store, identity, |request_id| {
        chat_checkpoint_after_acquire(ctx, request_id, label)
    })
    .await?;
    println!("[checkpoint '{label}' created]");
    Ok(())
}

async fn chat_checkpoint_after_acquire<S>(
    ctx: &mut ChatSession<'_, S>,
    request_id: RequestId,
    label: &str,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let command = ctx
        .client
        .create_checkpoint_command(request_id, label.to_owned());
    send_frame(ctx.transport, ctx.channel, ctx.codec, &command).await?;
    let response = correlated_command_event(
        receive_frame(ctx.transport, ctx.channel, ctx.codec).await?,
        request_id,
    )?;
    ctx.client
        .apply_command_event(request_id, response)
        .await
        .map_err(|error| cli_err!(Protocol, "checkpoint response is invalid", error,))?;
    Ok(())
}

async fn chat_complete<S>(ctx: &mut ChatSession<'_, S>, confirmed: bool) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    if !confirmed {
        println!("[completing the session ends it; run /complete confirm to proceed]");
        return Ok(());
    }
    let identity = command_identity(
        ctx.client
            .complete_session_command(RequestId::from_uuid(Id::nil())),
    )?;
    run_pending_command(ctx.pending_store, identity, |request_id| {
        chat_complete_after_acquire(ctx, request_id)
    })
    .await?;
    println!("[session completed]");
    Ok(())
}

async fn chat_complete_after_acquire<S>(
    ctx: &mut ChatSession<'_, S>,
    request_id: RequestId,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let command = ctx.client.complete_session_command(request_id);
    send_frame(ctx.transport, ctx.channel, ctx.codec, &command).await?;
    let response = correlated_command_event(
        receive_frame(ctx.transport, ctx.channel, ctx.codec).await?,
        request_id,
    )?;
    ctx.client
        .apply_command_event(request_id, response)
        .await
        .map_err(|error| cli_err!(Protocol, "complete-session response is invalid", error,))?;
    Ok(())
}

/// Default `Execute` parameters chat's `/exec` can't override (matching the
/// one-shot `tau execute` CLI's own defaults). Use `tau execute` directly for
/// a custom directory, environment, timeout, or output limit.
const CHAT_EXEC_TIMEOUT_MS: u64 = 30_000;
const CHAT_EXEC_OUTPUT_LIMIT: usize = 262_144;

/// Splits `/exec`'s argument text into `(workspace, revision, program,
/// arguments)`. Returns `None` when fewer than the three required tokens are
/// present; extracted as a pure function so this parsing is unit-testable
/// without a live `ChatSession`.
fn parse_exec_tokens(rest: &str) -> Option<(String, String, String, Vec<String>)> {
    let mut tokens = rest.split_whitespace();
    let workspace = tokens.next()?.to_owned();
    let revision = tokens.next()?.to_owned();
    let program = tokens.next()?.to_owned();
    let arguments = tokens.map(str::to_owned).collect();
    Some((workspace, revision, program, arguments))
}

async fn chat_exec<S>(ctx: &mut ChatSession<'_, S>, rest: &str) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let Some((workspace, revision, program, arguments)) = parse_exec_tokens(rest) else {
        println!("[usage: /exec <workspace> <revision> <program> [args...]]");
        return Ok(());
    };

    let template = protocol::Command::EnqueueExecute {
        request_id: Id::nil(),
        session_id: ctx.session_id.into_uuid(),
        workspace: workspace.clone(),
        revision: revision.clone(),
        program: program.clone(),
        arguments: arguments.clone(),
        directory: None,
        environment: BTreeMap::new(),
        timeout_ms: CHAT_EXEC_TIMEOUT_MS,
        output_limit: CHAT_EXEC_OUTPUT_LIMIT,
    };
    let identity = template.identity();
    let accepted = run_pending_command(ctx.pending_store, identity, |request_id| {
        chat_exec_after_acquire(ctx, request_id, workspace, revision, program, arguments)
    })
    .await?;

    println!("[queued: {}]", accepted.item.item_id);
    Ok(())
}

async fn chat_exec_after_acquire<S>(
    ctx: &mut ChatSession<'_, S>,
    request_id: RequestId,
    workspace: String,
    revision: String,
    program: String,
    arguments: Vec<String>,
) -> Result<protocol::QueueAcceptedResponse, Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let frame = protocol::Frame::new(Message::Command(protocol::Command::EnqueueExecute {
        request_id: request_id.into_uuid(),
        session_id: ctx.session_id.into_uuid(),
        workspace,
        revision,
        program,
        arguments,
        directory: None,
        environment: BTreeMap::new(),
        timeout_ms: CHAT_EXEC_TIMEOUT_MS,
        output_limit: CHAT_EXEC_OUTPUT_LIMIT,
    }));
    send_frame(ctx.transport, ctx.channel, ctx.codec, &frame).await?;
    correlated_queue_accepted(
        receive_frame(ctx.transport, ctx.channel, ctx.codec).await?,
        request_id,
    )
}

/// Runs `acquire → work → clear`, retaining the local pending record when
/// `work` fails because the command may already have committed remotely.
///
/// A successful `work` has received and locally applied a correlated durable
/// result, so only that outcome clears the record. An uncertain command stays
/// retryable with its original request identity until the user explicitly
/// abandons it with `/abandon confirm`.
async fn run_pending_command<F, Fut, T>(
    pending_store: &PendingStore,
    identity: CommandIdentity,
    work: F,
) -> Result<T, Error>
where
    F: FnOnce(RequestId) -> Fut,
    Fut: Future<Output = Result<T, Error>>,
{
    let request_id = pending_store.acquire(identity, None).await?;
    let result = work(request_id).await;
    if result.is_ok() {
        pending_store.clear(request_id, identity).await?;
    }
    result
}

/// Enqueues one chat message and returns after the master durably accepts it.
///
/// Any failure leaves the pending record intact because transport, response
/// correlation, local application, and resynchronization failures cannot
/// prove that the master did not commit the command. The next attempt reuses
/// the original request identity.
async fn run_chat_turn<S>(ctx: &mut ChatSession<'_, S>, content: &str) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let identity = command_identity(
        ctx.client
            .enqueue_message_command(RequestId::from_uuid(Id::nil()), content),
    )?;
    debug!("acquiring a durable request id for the message");
    run_pending_command(ctx.pending_store, identity, |request_id| {
        run_chat_turn_after_acquire(ctx, request_id, content)
    })
    .await
}

async fn run_chat_turn_after_acquire<S>(
    ctx: &mut ChatSession<'_, S>,
    request_id: RequestId,
    content: &str,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    info!(request_id = %request_id, "sending chat message");
    let command = ctx
        .client
        .enqueue_message_command(request_id, content.to_owned());
    send_frame(ctx.transport, ctx.channel, ctx.codec, &command).await?;
    info!(
        request_id = %request_id,
        "waiting for master's queue acceptance"
    );
    let accepted = correlated_queue_accepted(
        receive_frame(ctx.transport, ctx.channel, ctx.codec).await?,
        request_id,
    )?;
    println!("[queued: {}]", accepted.item.item_id);
    Ok(())
}

/// Reconnects the chat session's transport and secure channel after a
/// connection-level failure, without exiting the REPL.
///
/// Retries with a short backoff while still reading stdin, so the user can
/// type `/exit` (returns `Ok(false)`) instead of the terminal appearing
/// frozen. Returns `Ok(true)` once reconnected and resynchronized.
async fn reconnect_chat_session<S>(
    lines: &mut ChatLines,
    ctx: &mut ChatSession<'_, S>,
    reconnect_config: &ChatReconnectConfig<'_>,
) -> Result<bool, Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    println!("[reconnecting to master…]");
    let mut delay = Duration::from_millis(500);
    let (new_transport, new_channel) = loop {
        tokio::select! {
            biased;
            line = lines.next_line() => {
                if !handle_reconnect_input(line)? {
                    return Ok(false);
                }
            }
            established = establish_session(
                reconnect_config.master_url,
                reconnect_config.identity,
                reconnect_config.expected_master_key,
            ) => {
                match established {
                    Ok(session) => break session,
                    Err(error) => {
                        warn!(error = %error.message(), "reconnect attempt failed");
                        loop {
                            match wait_for_reconnect_backoff(lines.next_line(), delay).await? {
                                ReconnectBackoff::Exit => return Ok(false),
                                ReconnectBackoff::Continue => {}
                                ReconnectBackoff::Elapsed => {
                                    delay = (delay * 2).min(Duration::from_secs(10));
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    *ctx.transport = new_transport;
    *ctx.channel = new_channel;

    let mut resume_exchange = TransportResumeExchange {
        transport: ctx.transport,
        channel: ctx.channel,
        codec: ctx.codec,
        deadline: operation_deadline(),
    };
    debug!("synchronizing local replica after reconnect");
    resume_until_complete(ctx.client, &mut resume_exchange).await?;
    let mut queue_exchange = TransportResumeExchange {
        transport: ctx.transport,
        channel: ctx.channel,
        codec: ctx.codec,
        deadline: operation_deadline(),
    };
    resume_queue_until_complete(ctx.client, &mut queue_exchange).await?;
    println!("[reconnected]");
    Ok(true)
}

enum ReconnectBackoff {
    Continue,
    Exit,
    Elapsed,
}

fn handle_reconnect_input(line: std::io::Result<Option<String>>) -> Result<bool, Error> {
    let Some(line) = line.map_err(|error| cli_err!(Output, "failed to read chat input", error,))?
    else {
        return Ok(false);
    };
    let typed = line.trim();
    if typed == "/exit" || typed == "/quit" {
        return Ok(false);
    }
    if !typed.is_empty() {
        println!("[still reconnecting to master; message not sent]");
    }
    Ok(true)
}

async fn wait_for_reconnect_backoff<F>(input: F, delay: Duration) -> Result<ReconnectBackoff, Error>
where
    F: Future<Output = std::io::Result<Option<String>>>,
{
    tokio::select! {
        biased;
        line = input => {
            if handle_reconnect_input(line)? {
                Ok(ReconnectBackoff::Continue)
            } else {
                Ok(ReconnectBackoff::Exit)
            }
        }
        () = tokio::time::sleep(delay) => Ok(ReconnectBackoff::Elapsed),
    }
}

async fn chat_sessions<S>(ctx: &mut ChatSession<'_, S>) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let request_id = RequestId::new().map_err(id_error)?;
    let command = protocol::Frame::new(Message::Command(protocol::Command::ListSessions {
        request_id: request_id.into(),
        after: Id::nil(),
        page_sessions: 32,
    }));
    send_frame(ctx.transport, ctx.channel, ctx.codec, &command).await?;
    let frame = receive_frame(ctx.transport, ctx.channel, ctx.codec).await?;
    let Message::SessionList(response) = frame.message else {
        return Err(cli_err!(
            Protocol,
            "master did not return a session list response"
        ));
    };
    if RequestId::from(response.request_id) != request_id {
        return Err(cli_err!(
            Protocol,
            "session list response request id does not match"
        ));
    }
    if response.sessions.is_empty() {
        println!("no sessions");
    } else {
        for summary in &response.sessions {
            println!(
                "{}  {}  created={}",
                summary.session_id, summary.status, summary.created_at.seconds
            );
        }
        if response.has_more {
            println!("(more sessions available)");
        }
    }
    Ok(())
}

/// Lists configured models when `rest` is empty, configures an OpenRouter
/// profile with `/model add openrouter <alias> <model>`, or selects the single
/// alias supplied by `/model <alias>`.
async fn chat_model<S>(
    ctx: &mut ChatSession<'_, S>,
    lines: &mut ChatLines,
    rest: &str,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    if rest.is_empty() {
        return chat_model_list(ctx).await;
    }
    if rest == "add" {
        return chat_model_add_wizard(ctx, lines).await;
    }
    if let Some((alias, model)) = parse_openrouter_profile(rest) {
        return chat_model_add_openrouter(ctx, lines, alias, model).await;
    }
    let Some(profile) = parse_model_profile_alias(rest) else {
        println!("[usage: /model <alias> | /model add [openrouter <alias> <model>]]");
        return Ok(());
    };

    let identity = command_identity(
        ctx.client
            .select_model_profile_command(RequestId::from_uuid(Id::nil()), profile),
    )?;
    run_pending_command(ctx.pending_store, identity, |request_id| {
        chat_model_select_after_acquire(ctx, request_id, profile)
    })
    .await?;
    println!("[model profile '{profile}' selected]");
    Ok(())
}

fn parse_openrouter_profile(rest: &str) -> Option<(&str, &str)> {
    let mut items = rest.split_whitespace();
    if items.next()? != "add" || items.next()? != "openrouter" {
        return None;
    }
    let result = (items.next()?, items.next()?);
    items.next().is_none().then_some(result)
}

async fn chat_model_add_openrouter<S>(
    ctx: &mut ChatSession<'_, S>,
    lines: &mut ChatLines,
    alias: &str,
    model: &str,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let api_key =
        ::tokio::task::spawn_blocking(|| rpassword::prompt_password("OpenRouter API key: "))
            .await
            .map_err(|error| cli_err!(Startup, "OpenRouter API key prompt task failed", error,))?
            .map_err(|error| cli_err!(Startup, "failed to read OpenRouter API key", error,))?;
    let api_key = protocol::ModelProfileApiKey::try_from(api_key)
        .map_err(|error| cli_err!(Protocol, "OpenRouter API key is invalid", error,))?;
    println!(
        "Review profile:\n  Alias: {alias}\n  Provider: OpenRouter\n  Model: {model}\n  API key: supplied and hidden"
    );
    if !wizard_confirm(lines).await? {
        println!("[model setup cancelled]");
        return Ok(());
    }
    chat_model_add_profile(
        ctx,
        alias,
        protocol::ModelProfileConfiguration::OpenRouter {
            model: model.to_owned(),
        },
        api_key,
    )
    .await
}

async fn chat_model_add_profile<S>(
    ctx: &mut ChatSession<'_, S>,
    alias: &str,
    configuration: protocol::ModelProfileConfiguration,
    api_key: protocol::ModelProfileApiKey,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let request_id = RequestId::new().map_err(id_error)?;
    let command = ctx
        .client
        .add_model_profile_command(request_id, alias, configuration, api_key);
    send_frame(ctx.transport, ctx.channel, ctx.codec, &command).await?;
    let response = correlated_command_event(
        receive_frame(ctx.transport, ctx.channel, ctx.codec).await?,
        request_id,
    )?;
    ctx.client
        .apply_command_event(request_id, response)
        .await
        .map_err(|error| cli_err!(Protocol, "model profile response is invalid", error))?;
    println!("[model profile '{alias}' configured and selected]");
    Ok(())
}

async fn chat_model_add_wizard<S>(
    ctx: &mut ChatSession<'_, S>,
    lines: &mut ChatLines,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    println!(
        "Add a model provider:\n\n1. OpenRouter\n   One key for a large model catalog and routing.\n\n2. Custom OpenAI-compatible endpoint\n   A Bearer-authenticated Chat Completions API at your HTTPS base URL."
    );
    let Some(provider) = wizard_prompt(lines, "Choose [1-2]: ").await? else {
        println!("[model setup cancelled]");
        return Ok(());
    };
    let (default_alias, configuration) = match provider.as_str() {
        "1" => {
            let Some(alias) = wizard_prompt(lines, "Profile alias [openrouter-main]: ").await?
            else {
                println!("[model setup cancelled]");
                return Ok(());
            };
            if is_wizard_back(&alias) {
                return Box::pin(chat_model_add_wizard(ctx, lines)).await;
            }
            let Some(model) = wizard_prompt(lines, "Model ID: ").await? else {
                println!("[model setup cancelled]");
                return Ok(());
            };
            if is_wizard_back(&model) {
                return Box::pin(chat_model_add_wizard(ctx, lines)).await;
            }
            (
                if alias.is_empty() {
                    "openrouter-main".to_owned()
                } else {
                    alias
                },
                protocol::ModelProfileConfiguration::OpenRouter { model },
            )
        }
        "2" => {
            println!(
                "Use an HTTPS API base URL, for example https://gateway.example.com/openai. Do not paste a full /chat/completions URL."
            );
            let Some(alias) = wizard_prompt(lines, "Profile alias [compatible-main]: ").await?
            else {
                println!("[model setup cancelled]");
                return Ok(());
            };
            if is_wizard_back(&alias) {
                return Box::pin(chat_model_add_wizard(ctx, lines)).await;
            }
            let Some(model) = wizard_prompt(lines, "Model ID: ").await? else {
                println!("[model setup cancelled]");
                return Ok(());
            };
            if is_wizard_back(&model) {
                return Box::pin(chat_model_add_wizard(ctx, lines)).await;
            }
            let Some(base_url) = wizard_prompt(lines, "API base URL: ").await? else {
                println!("[model setup cancelled]");
                return Ok(());
            };
            if is_wizard_back(&base_url) {
                return Box::pin(chat_model_add_wizard(ctx, lines)).await;
            }
            (
                if alias.is_empty() {
                    "compatible-main".to_owned()
                } else {
                    alias
                },
                protocol::ModelProfileConfiguration::OpenAiCompatible { model, base_url },
            )
        }
        _ => {
            println!("[choose 1 or 2]");
            return Ok(());
        }
    };
    let api_key =
        ::tokio::task::spawn_blocking(|| rpassword::prompt_password("API key (hidden): "))
            .await
            .map_err(|error| cli_err!(Startup, "API key prompt task failed", error))?
            .map_err(|error| cli_err!(Startup, "failed to read API key", error))?;
    let api_key = protocol::ModelProfileApiKey::try_from(api_key)
        .map_err(|error| cli_err!(Protocol, "API key is invalid", error))?;
    println!(
        "Review profile:\n  Alias: {default_alias}\n  Provider: {}\n  Model: {}{}\n  API key: supplied and hidden",
        match &configuration {
            protocol::ModelProfileConfiguration::OpenRouter { .. } => "OpenRouter",
            protocol::ModelProfileConfiguration::OpenAiCompatible { .. } =>
                "Custom OpenAI-compatible",
        },
        configuration.model(),
        match &configuration {
            protocol::ModelProfileConfiguration::OpenAiCompatible { base_url, .. } =>
                format!("\n  API base URL: {base_url}"),
            protocol::ModelProfileConfiguration::OpenRouter { .. } => String::new(),
        }
    );
    if !wizard_confirm(lines).await? {
        println!("[model setup cancelled]");
        return Ok(());
    }
    chat_model_add_profile(ctx, &default_alias, configuration, api_key).await
}

/// Reads an explicit wizard confirmation. Empty input defaults to yes, while
/// unknown input remains local to the wizard and can never commit a profile.
async fn wizard_confirm(lines: &mut ChatLines) -> Result<bool, Error> {
    loop {
        let Some(value) =
            wizard_prompt(lines, "Save and select for this chat session? [Y/n]: ").await?
        else {
            return Ok(false);
        };
        match value.to_ascii_lowercase().as_str() {
            "" | "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => println!("[enter y or n, or cancel]"),
        }
    }
}

async fn wizard_prompt(lines: &mut ChatLines, prompt: &str) -> Result<Option<String>, Error> {
    loop {
        print!("{prompt}");
        std::io::stdout()
            .flush()
            .map_err(|error| cli_err!(Output, "failed to flush model setup prompt", error))?;
        let value = lines
            .next_line()
            .await
            .map_err(|error| cli_err!(Output, "failed to read model setup input", error))?;
        let Some(value) = value else {
            return Ok(None);
        };
        let value = value.trim().to_owned();
        if value.eq_ignore_ascii_case("cancel") {
            return Ok(None);
        }
        if value.eq_ignore_ascii_case("help") {
            println!("[enter a value; use back to restart setup or cancel to discard it]");
            continue;
        }
        return Ok(Some(value));
    }
}

fn is_wizard_back(value: &str) -> bool {
    value.eq_ignore_ascii_case("back")
}

/// Parses exactly one model-profile alias for `/model <alias>`.
fn parse_model_profile_alias(rest: &str) -> Option<&str> {
    let mut aliases = rest.split_whitespace();
    let profile = aliases.next()?;
    aliases.next().is_none().then_some(profile)
}

async fn chat_model_list<S>(ctx: &mut ChatSession<'_, S>) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let request_id = RequestId::new().map_err(id_error)?;
    let command = ctx.client.list_model_profiles_command(request_id);
    send_frame(ctx.transport, ctx.channel, ctx.codec, &command).await?;
    let response = correlated_model_profile_list(
        receive_frame(ctx.transport, ctx.channel, ctx.codec).await?,
        request_id,
        ctx.session_id,
    )?;
    if response.profiles.is_empty() {
        println!("no model profiles configured");
    } else {
        println!("configured model profiles:");
        for profile in response.profiles {
            let active = if profile.active { "*" } else { " " };
            println!(
                "{active} {}  {}  {}",
                profile.alias,
                model_provider_name(profile.provider),
                profile.model,
            );
        }
    }
    Ok(())
}

fn model_provider_name(provider: protocol::ModelProviderKind) -> &'static str {
    match provider {
        protocol::ModelProviderKind::OpenAiCompatible => "openai-compatible",
        protocol::ModelProviderKind::OpenRouter => "openrouter",
    }
}

async fn chat_model_select_after_acquire<S>(
    ctx: &mut ChatSession<'_, S>,
    request_id: RequestId,
    profile: &str,
) -> Result<(), Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let command = ctx
        .client
        .select_model_profile_command(request_id, profile.to_owned());
    send_frame(ctx.transport, ctx.channel, ctx.codec, &command).await?;
    let response = correlated_command_event(
        receive_frame(ctx.transport, ctx.channel, ctx.codec).await?,
        request_id,
    )?;
    ctx.client
        .apply_command_event(request_id, response)
        .await
        .map_err(|error| cli_err!(Protocol, "model-profile response is invalid", error,))?;
    Ok(())
}

#[cfg(test)]
async fn handle_chat_response<S>(
    client: &mut Client<S>,
    frame: protocol::Frame,
    request_id: RequestId,
    session_id: SessionId,
) -> Result<String, Error>
where
    S: client_core::re_exports::ReplicaStore,
{
    let response = correlated_chat_response(frame, request_id, session_id)?;
    client
        .apply_received_event(response.user_event)
        .await
        .map_err(|error| cli_err!(Protocol, "master sent an invalid committed event", error,))?;
    Ok(response.content)
}

mod command_args;
mod workflow;
use workflow::*;
mod output;
mod pending;
pub mod prelude;
pub mod re_exports;

#[cfg(test)]
mod tests {
    use super::*;
    use event_log::{EventId, EventLog, EventPayload, Timestamp};
    use protocol::{WireEvent, WireEventPayload, WireTimestamp};
    use replica::to_wire_event;

    struct PendingCommandFixture {
        directory: PathBuf,
    }

    impl PendingCommandFixture {
        fn new(label: &str) -> Self {
            let directory = std::env::temp_dir().join(format!(
                "tau-cli-{label}-{}",
                RequestId::new().expect("test request ID")
            ));
            std::fs::create_dir(&directory).expect("test pending directory");
            Self { directory }
        }

        fn path(&self) -> PathBuf {
            self.directory.join("pending.json")
        }

        fn store(&self) -> PendingStore {
            PendingStore::new(self.path())
        }
    }

    impl Drop for PendingCommandFixture {
        fn drop(&mut self) {
            let _cleanup_result = std::fs::remove_dir_all(&self.directory);
        }
    }

    fn pending_command_identity() -> CommandIdentity {
        protocol::Command::AppendMessage {
            request_id: Id::nil(),
            session_id: Id::from_u128(7),
            content: "message".to_owned(),
        }
        .identity()
    }

    fn response(request_id: RequestId, session_id: SessionId) -> ChatResponse {
        ChatResponse {
            request_id: request_id.into_uuid(),
            session_id: session_id.into_uuid(),
            user_event: WireEvent {
                session_id: session_id.into_uuid(),
                sequence: 1,
                event_id: Id::new_v4().unwrap(),
                occurred_at: WireTimestamp {
                    seconds: 1,
                    nanoseconds: 0,
                },
                previous_hash: None,
                hash: [7; 32],
                payload: WireEventPayload::Message {
                    content: "hello".into(),
                },
            },
            content: "model answer".into(),
        }
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn chat_preserves_an_overridden_uncertain_command_until_abandoned() {
        let fixture = PendingCommandFixture::new("pending-command");
        let store = fixture.store();
        let identity = pending_command_identity();
        let issued = std::cell::Cell::new(None);

        let error = run_pending_command(&store, identity, |request_id| {
            issued.set(Some(request_id));
            async { Err::<(), _>(cli_err!(Transport, "response was not received")) }
        })
        .await
        .expect_err("uncertain command must be reported");
        assert_eq!(error.kind(), ErrorKind::Transport);

        let session_id = SessionId::from_uuid(Id::from_u128(8));
        let chat_store =
            chat_pending_store(&store, Some(&fixture.path()), &fixture.path(), session_id);
        let retained = chat_store
            .acquire(identity, None)
            .await
            .expect("chat must preserve the uncertain command request ID");
        assert_eq!(Some(retained), issued.get());
        let changed = chat_store
            .acquire(CommandIdentity::from_bytes([9; 32]), None)
            .await
            .expect_err("chat must not replace an uncertain one-shot command");
        assert_eq!(changed.kind(), ErrorKind::Pending);

        chat_abandon(&chat_store, false)
            .await
            .expect("unconfirmed abandonment is informational");
        assert!(
            fixture.path().exists(),
            "unconfirmed abandonment retains the record"
        );
        chat_abandon(&chat_store, true)
            .await
            .expect("explicit abandonment clears the record");
        assert!(
            !fixture.path().exists(),
            "explicit abandonment removes the retained record"
        );
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn cancelled_pending_command_retains_its_request_identity() {
        let fixture = PendingCommandFixture::new("cancelled-pending-command");
        let store = fixture.store();
        let identity = pending_command_identity();
        let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
        let task_store = store.clone();
        let task = tokio::spawn(async move {
            run_pending_command(&task_store, identity, |request_id| async move {
                let _sent = started_sender.send(request_id);
                std::future::pending::<Result<(), Error>>().await
            })
            .await
        });
        let issued = started_receiver
            .await
            .expect("pending command started after persisting its request ID");
        task.abort();
        let cancelled = task.await.expect_err("pending command task was cancelled");
        assert!(cancelled.is_cancelled());

        let retained = store
            .acquire(identity, None)
            .await
            .expect("cancelled command must retain its request ID");
        assert_eq!(retained, issued);
        store
            .clear_stale()
            .await
            .expect("test pending record cleanup");
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn reconnect_backoff_accepts_exit_without_waiting_for_its_timer() {
        let outcome = wait_for_reconnect_backoff(
            async { Ok(Some("/exit".to_owned())) },
            Duration::from_secs(60),
        )
        .await
        .expect("queued exit is valid reconnect input");
        assert!(matches!(outcome, ReconnectBackoff::Exit));
    }

    #[test]
    fn renders_correlated_model_content() {
        let request_id = RequestId::new().unwrap();
        let session_id = SessionId::new().unwrap();
        let result = correlated_chat_response(
            protocol::Frame::new(Message::ChatResponse(response(request_id, session_id))),
            request_id,
            session_id,
        )
        .unwrap();
        assert_eq!(result.content, "model answer");
    }

    #[test]
    fn correlates_model_profile_lists_to_the_active_chat_session() {
        let request_id = RequestId::new().unwrap();
        let session_id = SessionId::new().unwrap();
        let response = protocol::ModelProfileListResponse {
            request_id: request_id.into_uuid(),
            session_id: session_id.into_uuid(),
            profiles: vec![protocol::ModelProfile {
                alias: "openrouter".into(),
                provider: protocol::ModelProviderKind::OpenRouter,
                model: "openai/gpt-5".into(),
                active: true,
            }],
        };
        let response = correlated_model_profile_list(
            protocol::Frame::new(Message::ModelProfileList(response)),
            request_id,
            session_id,
        )
        .unwrap();

        assert_eq!(response.profiles.len(), 1);
        let profile = response
            .profiles
            .first()
            .expect("list response contains the asserted profile");
        assert!(profile.active);
        assert_eq!(model_provider_name(profile.provider), "openrouter");
    }

    #[test]
    fn rejects_model_profile_list_for_another_session() {
        let request_id = RequestId::new().unwrap();
        let response = protocol::ModelProfileListResponse {
            request_id: request_id.into_uuid(),
            session_id: SessionId::new().unwrap().into_uuid(),
            profiles: Vec::new(),
        };
        let error = correlated_model_profile_list(
            protocol::Frame::new(Message::ModelProfileList(response)),
            request_id,
            SessionId::new().unwrap(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Protocol);
        assert_eq!(
            error.message(),
            "master returned a response for another session"
        );
    }

    #[test]
    fn model_command_accepts_exactly_one_alias() {
        assert_eq!(parse_model_profile_alias("openrouter"), Some("openrouter"));
        assert_eq!(
            parse_model_profile_alias(" openrouter "),
            Some("openrouter")
        );
        assert_eq!(parse_model_profile_alias(""), None);
        assert_eq!(parse_model_profile_alias("openrouter extra"), None);
        assert!(CHAT_COMMANDS.iter().any(|(name, args, _)| {
            *name == "model" && *args == "[alias] | add openrouter <alias> <model>"
        }));
    }

    #[test]
    fn openrouter_add_command_never_parses_an_inline_api_key() {
        assert_eq!(
            parse_openrouter_profile("add openrouter router openai/gpt-5"),
            Some(("router", "openai/gpt-5"))
        );
        assert!(parse_openrouter_profile("add openrouter router openai/gpt-5 sk-secret").is_none());
        assert!(parse_openrouter_profile("add openrouter router").is_none());
    }

    #[test]
    fn rejects_wrong_request_and_session_ids() {
        let request_id = RequestId::new().unwrap();
        let session_id = SessionId::new().unwrap();
        let other_request = RequestId::new().unwrap();
        let other_session = SessionId::new().unwrap();
        let frame =
            protocol::Frame::new(Message::ChatResponse(response(other_request, session_id)));
        assert_eq!(
            correlated_chat_response(frame, request_id, session_id)
                .unwrap_err()
                .kind(),
            ErrorKind::Protocol
        );
        let frame =
            protocol::Frame::new(Message::ChatResponse(response(request_id, other_session)));
        assert_eq!(
            correlated_chat_response(frame, request_id, session_id)
                .unwrap_err()
                .kind(),
            ErrorKind::Protocol
        );
    }

    struct FakeChatFrameSource {
        frames: std::collections::VecDeque<protocol::Frame>,
    }

    impl ChatFrameSource for FakeChatFrameSource {
        fn recv_frame<'a>(
            &'a mut self,
        ) -> Pin<Box<dyn Future<Output = Result<protocol::Frame, Error>> + 'a>> {
            Box::pin(async move {
                self.frames
                    .pop_front()
                    .ok_or_else(|| cli_err!(Protocol, "no more fake frames queued"))
            })
        }
    }

    fn chunk_frame(
        request_id: RequestId,
        session_id: SessionId,
        sequence: u32,
        delta: &str,
    ) -> protocol::Frame {
        protocol::Frame::new(Message::ChatResponseChunk(protocol::ChatResponseChunk {
            request_id: request_id.into_uuid(),
            session_id: session_id.into_uuid(),
            sequence,
            delta: delta.to_owned(),
        }))
    }

    #[test]
    fn streaming_chunks_print_incrementally_with_no_double_print_of_the_final_content() {
        let runtime = runtime_base::tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let request_id = RequestId::new().unwrap();
            let session_id = SessionId::new().unwrap();
            let mut terminal_response = response(request_id, session_id);
            terminal_response.content = "Hello, world".into();
            let mut source = FakeChatFrameSource {
                frames: std::collections::VecDeque::from([
                    chunk_frame(request_id, session_id, 0, "Hel"),
                    chunk_frame(request_id, session_id, 1, "lo, "),
                    chunk_frame(request_id, session_id, 2, "world"),
                    protocol::Frame::new(Message::ChatResponse(terminal_response)),
                ]),
            };
            let mut output = Vec::new();
            let (frame, streamed_any) = receive_chat_frames_until_terminal(
                &mut source,
                &mut output,
                request_id,
                session_id,
            )
            .await
            .unwrap();
            // The chunks alone must fully render the content: the terminal
            // frame's own content must never be printed again on top of this.
            assert!(streamed_any);
            assert_eq!(String::from_utf8(output).unwrap(), "Hello, world");
            let Message::ChatResponse(response) = frame.message else {
                panic!("expected the terminal chat response frame");
            };
            assert_eq!(response.content, "Hello, world");
        });
    }

    #[test]
    fn no_chunks_leaves_output_empty_and_reports_no_streaming() {
        let runtime = runtime_base::tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let request_id = RequestId::new().unwrap();
            let session_id = SessionId::new().unwrap();
            let mut source = FakeChatFrameSource {
                frames: std::collections::VecDeque::from([protocol::Frame::new(
                    Message::ChatResponse(response(request_id, session_id)),
                )]),
            };
            let mut output = Vec::new();
            let (frame, streamed_any) = receive_chat_frames_until_terminal(
                &mut source,
                &mut output,
                request_id,
                session_id,
            )
            .await
            .unwrap();
            assert!(!streamed_any);
            assert!(output.is_empty());
            assert!(matches!(frame.message, Message::ChatResponse(_)));
        });
    }

    #[test]
    fn rejects_a_chunk_for_another_request_or_session() {
        let runtime = runtime_base::tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let request_id = RequestId::new().unwrap();
            let session_id = SessionId::new().unwrap();
            let mut source = FakeChatFrameSource {
                frames: std::collections::VecDeque::from([chunk_frame(
                    RequestId::new().unwrap(),
                    session_id,
                    0,
                    "x",
                )]),
            };
            let mut output = Vec::new();
            let error = receive_chat_frames_until_terminal(
                &mut source,
                &mut output,
                request_id,
                session_id,
            )
            .await
            .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Protocol);
        });
    }

    #[test]
    fn renders_correlated_protocol_error_safely() {
        let request_id = RequestId::new().unwrap();
        let frame = protocol::Frame::new(Message::Error {
            request_id: None,
            error: protocol::WireError::new(protocol::WireErrorCode::InvalidRequest, "bad input"),
        });
        let error =
            correlated_chat_response(frame, request_id, SessionId::new().unwrap()).unwrap_err();
        assert_eq!(error.message(), "bad input");
    }

    #[test]
    fn renders_correlated_protocol_error_with_matching_request() {
        let request_id = RequestId::new().unwrap();
        let frame = protocol::Frame::new(Message::Error {
            request_id: Some(request_id.into_uuid()),
            error: protocol::WireError::new(protocol::WireErrorCode::InvalidRequest, "bad input"),
        });
        let error =
            correlated_chat_response(frame, request_id, SessionId::new().unwrap()).unwrap_err();
        assert_eq!(error.message(), "bad input");
    }

    #[test]
    fn rejects_error_for_another_request() {
        let request_id = RequestId::new().unwrap();
        let frame = protocol::Frame::new(Message::Error {
            request_id: Some(RequestId::new().unwrap().into_uuid()),
            error: protocol::WireError::new(protocol::WireErrorCode::Conflict, "conflict"),
        });
        let error =
            correlated_chat_response(frame, request_id, SessionId::new().unwrap()).unwrap_err();
        assert_eq!(
            error.message(),
            "master returned an error for another request"
        );
    }

    #[test]
    fn master_key_parser_requires_exact_hex_key_material() {
        let encoded = "ab".repeat(protocol::NOISE_STATIC_KEY_LENGTH);
        assert_eq!(decode_hex_key(&encoded).unwrap(), vec![0xab; 32]);
        assert_eq!(
            decode_hex_key(&"ab".repeat(protocol::NOISE_STATIC_KEY_LENGTH - 1))
                .unwrap_err()
                .kind(),
            ErrorKind::Pairing
        );
        assert_eq!(
            decode_hex_key(&format!(
                "{}zz",
                "ab".repeat(protocol::NOISE_STATIC_KEY_LENGTH - 1)
            ))
            .unwrap_err()
            .kind(),
            ErrorKind::Pairing
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_native_credentials_fail_without_filesystem_fallback() {
        let error = match instantiate_key_store(CredentialBackend::Native, None) {
            Ok(_) => panic!("linux must not silently select a filesystem fallback"),
            Err(error) => error,
        };
        assert_eq!(error.kind(), ErrorKind::KeyStore);
        instantiate_key_store(
            CredentialBackend::Filesystem,
            Some(std::env::temp_dir().join("tau-cli-linux-key-store-selection")),
        )
        .unwrap();
    }

    #[test]
    fn applies_and_renders_a_correlated_chat_response() {
        let runtime = runtime_base::tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let session_id = SessionId::new().unwrap();
            let store = SqliteReplicaStore::connect("sqlite::memory:")
                .await
                .unwrap();
            let verification_store = store.clone();
            let mut client = Client::from_empty(store, session_id);
            let mut log = EventLog::new(session_id);
            let started = log
                .append(
                    EventId::new().unwrap(),
                    Timestamp::from_unix_timestamp(1).unwrap(),
                    EventPayload::SessionStarted,
                )
                .unwrap();
            let user_event = log
                .append(
                    EventId::new().unwrap(),
                    Timestamp::from_unix_timestamp(2).unwrap(),
                    EventPayload::Message {
                        content: "hello".into(),
                    },
                )
                .unwrap();
            client
                .apply_received_event(to_wire_event(&started))
                .await
                .unwrap();
            let request_id = RequestId::new().unwrap();
            let frame = protocol::Frame::new(Message::ChatResponse(ChatResponse {
                request_id: request_id.into_uuid(),
                session_id: session_id.into_uuid(),
                user_event: to_wire_event(&user_event),
                content: "deterministic answer".into(),
            }));

            let content = handle_chat_response(&mut client, frame, request_id, session_id)
                .await
                .unwrap();
            assert_eq!(content, "deterministic answer");
            assert_eq!(client.snapshot().event_count(), 2);
            assert_eq!(
                verification_store
                    .load_events(session_id)
                    .await
                    .unwrap()
                    .len(),
                2
            );
        });
    }

    #[test]
    fn rejects_unexpected_event_response() {
        let session_id = SessionId::new().unwrap();
        let event = response(RequestId::new().unwrap(), session_id).user_event;
        let frame = protocol::Frame::new(Message::Event(event));
        assert_eq!(
            correlated_chat_response(frame, RequestId::new().unwrap(), session_id)
                .unwrap_err()
                .kind(),
            ErrorKind::Protocol
        );
    }

    #[test]
    fn consumes_all_resume_pages_in_order_before_returning() {
        let runtime = runtime_base::tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let session_id = SessionId::new().unwrap();
            let store = SqliteReplicaStore::connect("sqlite::memory:")
                .await
                .unwrap();
            let mut client = Client::from_empty(store, session_id);
            let mut log = EventLog::new(session_id);
            log.append(
                EventId::new().unwrap(),
                Timestamp::from_unix_timestamp(1).unwrap(),
                EventPayload::SessionStarted,
            )
            .unwrap();
            for index in 2..=7 {
                log.append(
                    EventId::new().unwrap(),
                    Timestamp::from_unix_timestamp(index).unwrap(),
                    EventPayload::Message {
                        content: format!("message {index}"),
                    },
                )
                .unwrap();
            }
            let events = log.events().to_vec();
            let pages = [
                sync_page(
                    session_id,
                    events.get(0..2).expect("first sync page range"),
                    false,
                ),
                sync_page(
                    session_id,
                    events.get(2..4).expect("second sync page range"),
                    false,
                ),
                sync_page(
                    session_id,
                    events.get(4..).expect("final sync page range"),
                    true,
                ),
            ];
            let mut exchange = TestResumeExchange::pages(pages.to_vec());
            resume_until_complete(&mut client, &mut exchange)
                .await
                .unwrap();

            assert_eq!(client.snapshot().event_count(), events.len());
            assert_eq!(
                client.snapshot().messages(),
                &[
                    "message 2".to_owned(),
                    "message 3".to_owned(),
                    "message 4".to_owned(),
                    "message 5".to_owned(),
                    "message 6".to_owned(),
                    "message 7".to_owned(),
                ]
            );
            assert_eq!(exchange.requests.len(), 3);
            let first_request = exchange.requests.first().expect("first resume request");
            let second_request = exchange.requests.get(1).expect("second resume request");
            let final_request = exchange.requests.get(2).expect("final resume request");
            assert_eq!(first_request.1, protocol::Cursor::beginning());
            assert_eq!(
                second_request.1,
                pages_cursor(events.get(1).expect("first page final event"))
            );
            assert_eq!(
                final_request.1,
                pages_cursor(events.get(3).expect("second page final event"))
            );
            assert_ne!(first_request.0, second_request.0);
            assert_ne!(second_request.0, final_request.0);
        });
    }

    #[test]
    fn rejects_an_incomplete_resume_page_without_cursor_progress() {
        let runtime = runtime_base::tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let session_id = SessionId::new().unwrap();
            let store = SqliteReplicaStore::connect("sqlite::memory:")
                .await
                .unwrap();
            let mut client = Client::from_empty(store, session_id);
            let page = protocol::SyncResponse {
                session_id: session_id.into_uuid(),
                events: Vec::new(),
                cursor: protocol::Cursor::beginning(),
                complete: false,
            };
            let mut exchange = TestResumeExchange::pages(vec![page]);
            let error = resume_until_complete(&mut client, &mut exchange)
                .await
                .unwrap_err();

            assert_eq!(error.kind(), ErrorKind::Protocol);
            assert_eq!(
                error.message(),
                "master returned an incomplete sync page without progress"
            );
            assert_eq!(exchange.requests.len(), 1);
            assert_eq!(client.snapshot().event_count(), 0);
            assert_eq!(client.cursor(), protocol::Cursor::beginning());
        });
    }

    #[test]
    fn cancellation_during_resume_exchange_preserves_client_state() {
        let runtime = runtime_base::tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let session_id = SessionId::new().unwrap();
            let store = SqliteReplicaStore::connect("sqlite::memory:")
                .await
                .unwrap();
            let mut client = Client::from_empty(store, session_id);

            let mut exchange = TestResumeExchange::pending();
            let result = tokio::time::timeout(
                std::time::Duration::from_millis(20),
                resume_until_complete(&mut client, &mut exchange),
            )
            .await;

            result.unwrap_err();
            assert_eq!(client.snapshot().event_count(), 0);
            assert_eq!(client.cursor(), protocol::Cursor::beginning());
        });
    }

    struct TestResumeExchange {
        pages: Vec<protocol::SyncResponse>,
        requests: Vec<(Id, protocol::Cursor)>,
        pending: bool,
    }

    impl TestResumeExchange {
        fn pages(pages: Vec<protocol::SyncResponse>) -> Self {
            Self {
                pages,
                requests: Vec::new(),
                pending: false,
            }
        }

        fn pending() -> Self {
            Self {
                pages: Vec::new(),
                requests: Vec::new(),
                pending: true,
            }
        }
    }

    impl ResumePageExchange for TestResumeExchange {
        fn exchange<'a>(
            &'a mut self,
            frame: protocol::Frame,
        ) -> Pin<Box<dyn Future<Output = Result<protocol::Frame, Error>> + 'a>> {
            if self.pending {
                let _ = frame;
                return Box::pin(std::future::pending());
            }
            let Message::Resume(request) = frame.message else {
                panic!("resume consumer must send a resume request");
            };
            self.requests.push((request.request_id, request.cursor));
            let page = self
                .pages
                .first()
                .cloned()
                .expect("resume consumer requested too many pages");
            self.pages.remove(0);
            Box::pin(async move { Ok(protocol::Frame::new(Message::Sync(page))) })
        }
    }

    fn sync_page(
        session_id: SessionId,
        events: &[event_log::LogEvent],
        complete: bool,
    ) -> protocol::SyncResponse {
        protocol::SyncResponse {
            session_id: session_id.into_uuid(),
            events: events.iter().map(replica::to_wire_event).collect(),
            cursor: pages_cursor(events.last().expect("sync page must contain an event")),
            complete,
        }
    }

    fn pages_cursor(event: &event_log::LogEvent) -> protocol::Cursor {
        protocol::Cursor {
            next_sequence: event.sequence() + 1,
            last_hash: Some(*event.hash().as_bytes()),
        }
    }

    #[test]
    fn session_id_is_optional_and_validated_when_supplied() {
        let session_id = SessionId::new().unwrap();
        assert_eq!(
            parse_configured_session_id(Some(&session_id.to_string())).unwrap(),
            Some(session_id)
        );
        assert_eq!(
            parse_configured_session_id(Some("not-a-uuid"))
                .unwrap_err()
                .kind(),
            ErrorKind::Startup
        );
    }

    #[test]
    fn local_status_requires_a_deliberate_replica_database() {
        let error = select_replica_database(None, None, true).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Startup);
        assert_eq!(
            error.message(),
            "status requires --replica-database or TAU_REPLICA_DATABASE"
        );
        assert_eq!(
            select_replica_database(Some("sqlite://replica.db".into()), None, true).unwrap(),
            "sqlite://replica.db"
        );
    }

    #[test]
    fn splits_a_slash_command_name_from_its_trimmed_argument() {
        assert_eq!(
            split_slash_command("checkpoint  ready to ship  "),
            ("checkpoint", "ready to ship")
        );
        assert_eq!(split_slash_command("help"), ("help", ""));
        assert_eq!(split_slash_command("exit"), ("exit", ""));
    }

    #[test]
    fn parses_exec_tokens_or_reports_missing_arguments() {
        assert_eq!(
            parse_exec_tokens("main HEAD echo hi there"),
            Some((
                "main".to_owned(),
                "HEAD".to_owned(),
                "echo".to_owned(),
                vec!["hi".to_owned(), "there".to_owned()]
            ))
        );
        assert_eq!(
            parse_exec_tokens("main HEAD echo"),
            Some((
                "main".to_owned(),
                "HEAD".to_owned(),
                "echo".to_owned(),
                vec![]
            ))
        );
        assert_eq!(parse_exec_tokens("main HEAD"), None);
        assert_eq!(parse_exec_tokens(""), None);
    }
}
