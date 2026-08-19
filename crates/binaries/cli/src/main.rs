#![forbid(unsafe_code)]

use std::{
    future::Future,
    pin::Pin,
    time::{Duration, Instant},
};

use client_core::Client;
use codec_json::JsonCodec;
use id_base::{Id, RequestId, SessionId};
use key_store::{DeviceCredential, FileKeyStore, KeyStore};
use protocol::{ChatResponse, Message};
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
        Entropy
    }
);

async fn run() -> Result<(), Error> {
    let configured_session_id = parse_optional_session_id(std::env::var("TAU_SESSION_ID"))?;
    let database_url =
        std::env::var("TAU_REPLICA_DATABASE").unwrap_or_else(|_| "sqlite::memory:".to_owned());
    let master_url =
        std::env::var("TAU_MASTER_URL").unwrap_or_else(|_| "ws://127.0.0.1:4321".to_owned());
    let key_store_path = std::env::var("TAU_KEY_STORE").unwrap_or_else(|_| ".tau/keys".to_owned());
    let key_store = FileKeyStore::new(key_store_path);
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

    let store = SqliteReplicaStore::connect(&database_url)
        .await
        .map_err(|error| cli_err!(Replica, "failed to open the replica database", error,))?;
    let mut transport = ClientTransport::connect_until(&master_url, operation_deadline())
        .await
        .map_err(|error| cli_err!(Transport, "failed to connect to the master", error,))?;
    let client_config = ClientConfig::new(identity).map_err(|error| {
        cli_err!(
            SecureChannel,
            "failed to initialize client configuration",
            error,
        )
    })?;
    let client_config = client_config
        .expected_server_static_key(expected_master_key)
        .map_err(|error| {
            cli_err!(
                SecureChannel,
                "failed to initialize client configuration",
                error,
            )
        })?;
    let mut handshake = ClientHandshake::new(client_config.clone())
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
    let mut channel = handshake
        .finish()
        .map_err(|error| cli_err!(SecureChannel, "failed to establish secure channel", error,))?;
    let codec = JsonCodec::default();

    if let Some(pairing_code) = pairing_code {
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
            || response.device_static_key != client_config.static_key().public_key()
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
    }

    let mut client = if let Some(session_id) = configured_session_id {
        Client::load(store, session_id)
            .await
            .map_err(|error| cli_err!(Replica, "failed to load the client replica", error,))?
    } else {
        let request_id = RequestId::new().map_err(id_error)?;
        let command = client_core::create_session_frame(request_id);
        send_frame(&mut transport, &mut channel, &codec, &command).await?;
        let frame = receive_frame(&mut transport, &mut channel, &codec).await?;
        let response = correlated_command_event(frame, request_id)?;
        Client::from_created_response(store, request_id, response)
            .await
            .map_err(
                |error| cli_err!(Replica, "failed to initialize the created session", error,),
            )?
    };
    let session_id = client.session_id();

    let resume_deadline = operation_deadline();
    let mut resume_exchange = TransportResumeExchange {
        transport: &mut transport,
        channel: &mut channel,
        codec: &codec,
        deadline: resume_deadline,
    };
    resume_until_complete(&mut client, &mut resume_exchange).await?;

    if let Some(content) = one_shot_message()? {
        let request_id = RequestId::new().map_err(id_error)?;
        let command = client.append_message_command(request_id, content);
        send_frame(&mut transport, &mut channel, &codec, &command).await?;
        let frame = receive_frame(&mut transport, &mut channel, &codec).await?;
        let content = handle_chat_response(&mut client, frame, request_id, session_id).await?;
        println!("{content}");
    }

    if let Ok(label) = std::env::var("TAU_CHECKPOINT_LABEL") {
        let request_id = RequestId::new().map_err(id_error)?;
        let command = client.create_checkpoint_command(request_id, label);
        send_frame(&mut transport, &mut channel, &codec, &command).await?;
        let frame = receive_frame(&mut transport, &mut channel, &codec).await?;
        let response = correlated_command_event(frame, request_id)?;
        client
            .apply_command_event(request_id, response)
            .await
            .map_err(|error| cli_err!(Protocol, "checkpoint response is invalid", error,))?;
    }

    if std::env::var_os("TAU_COMPLETE_SESSION").is_some() {
        let request_id = RequestId::new().map_err(id_error)?;
        let command = client.complete_session_command(request_id);
        send_frame(&mut transport, &mut channel, &codec, &command).await?;
        let frame = receive_frame(&mut transport, &mut channel, &codec).await?;
        let response = correlated_command_event(frame, request_id)?;
        client
            .apply_command_event(request_id, response)
            .await
            .map_err(|error| cli_err!(Protocol, "complete-session response is invalid", error,))?;
    }

    eprintln!(
        "connected to master for session {} ({} events)",
        client.session_id(),
        client.snapshot().event_count()
    );
    transport
        .close_until(operation_deadline())
        .await
        .map_err(|error| cli_err!(Transport, "failed to close the master connection", error,))
}

fn parse_optional_session_id(
    value: Result<String, std::env::VarError>,
) -> Result<Option<SessionId>, Error> {
    match value {
        Ok(value) => value
            .parse::<Id>()
            .map(SessionId::from_uuid)
            .map(Some)
            .map_err(|error| cli_err!(Startup, "TAU_SESSION_ID is not a UUID", error,)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(cli_err!(
            Startup,
            "TAU_SESSION_ID is not valid Unicode",
            error,
        )),
    }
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
    transport
        .send_until(bytes.into(), deadline)
        .await
        .map_err(|error| cli_err!(Transport, "failed to send protocol frame", error,))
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
            receive_frame_until(self.transport, self.channel, self.codec, deadline).await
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
    let bytes = transport
        .recv_until(deadline)
        .await
        .map_err(|error| cli_err!(Transport, "failed to receive protocol frame", error,))?
        .ok_or_else(|| cli_err!(Transport, "master closed the connection"))?;
    let bytes = channel
        .decrypt(&bytes)
        .map_err(|error| cli_err!(SecureChannel, "failed to decrypt protocol frame", error,))?;
    codec
        .decode_frame(&bytes)
        .map_err(|error| cli_err!(Codec, "failed to decode protocol frame", error,))
}

async fn load_key_material(
    key_store: FileKeyStore,
) -> Result<
    (
        FileKeyStore,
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
    key_store: &FileKeyStore,
    credential: DeviceCredential,
) -> Result<(), Error> {
    let key_store = key_store.clone();
    tokio::task::spawn_blocking(move || {
        key_store
            .save_device_credential("client", &credential)
            .map_err(|error| cli_err!(KeyStore, "failed to persist device credential", error,))
    })
    .await
    .map_err(|error| cli_err!(KeyStore, "key-store blocking task failed", error,))?
}

fn main() -> Result<(), Error> {
    let runtime = runtime_base::tokio::runtime::Runtime::new()
        .map_err(|error| cli_err!(Startup, "client runtime must start", error,))?;
    runtime.block_on(run())
}

fn operation_deadline() -> Instant {
    Instant::now()
        .checked_add(IO_TIMEOUT)
        .unwrap_or_else(Instant::now)
}

fn one_shot_message() -> Result<Option<String>, Error> {
    let automation = std::env::var("TAU_MESSAGE").ok();
    let mut arguments = std::env::args_os().skip(1);
    let positional = arguments
        .next()
        .map(|content| content.to_string_lossy().into_owned());
    select_one_shot_message(automation, positional, arguments.next().is_some())
}

fn select_one_shot_message(
    automation: Option<String>,
    positional: Option<String>,
    has_extra_positional: bool,
) -> Result<Option<String>, Error> {
    if automation.is_some() {
        return Ok(automation);
    }
    if has_extra_positional {
        return Err(cli_err!(
            Startup,
            "at most one positional message argument is supported"
        ));
    }
    Ok(positional)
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
        Message::Command(_)
        | Message::Pairing(_)
        | Message::Event(_)
        | Message::CommandEvent(_)
        | Message::Resume(_)
        | Message::Sync(_) => Err(cli_err!(Protocol, "master returned an unexpected response")),
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use event_log::{EventId, EventLog, EventPayload, Timestamp};
    use protocol::{WireEvent, WireEventPayload, WireTimestamp};
    use replica::to_wire_event;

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
    fn automation_message_takes_precedence_over_positional_validation() {
        assert_eq!(
            select_one_shot_message(Some("automation".into()), Some("argument".into()), true)
                .unwrap(),
            Some("automation".into())
        );
    }

    #[test]
    fn positional_message_rejects_extra_arguments() {
        let error = select_one_shot_message(None, Some("argument".into()), true).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Startup);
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
        assert_eq!(
            parse_optional_session_id(Err(std::env::VarError::NotPresent)).unwrap(),
            None
        );
        let session_id = SessionId::new().unwrap();
        assert_eq!(
            parse_optional_session_id(Ok(session_id.to_string())).unwrap(),
            Some(session_id)
        );
        assert_eq!(
            parse_optional_session_id(Ok("not-a-uuid".to_owned()))
                .unwrap_err()
                .kind(),
            ErrorKind::Startup
        );
    }
}
