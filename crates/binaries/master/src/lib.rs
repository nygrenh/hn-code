#![forbid(unsafe_code)]

use codec_json::JsonCodec;
use master_services::MasterService;
use protocol::{Command, Cursor, Frame, Message, ResumeRequest, SyncResponse};
use replica::to_wire_event;
use secure_channel::{ServerConfig, ServerHandshake};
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
        SecureChannel
    }
);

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

pub async fn run_master(database_url: &str, address: &str) -> Result<(), Error> {
    let service = open_master(database_url).await?;
    let server = ServerTransport::bind(address)
        .await
        .map_err(|error| master_err!(Startup, "failed to bind the master transport", error,))?;
    MasterEndpoint::new(service).serve(server).await
}

#[derive(Clone)]
pub struct MasterEndpoint<R> {
    service: MasterService<R>,
    codec: JsonCodec,
}

impl<R> MasterEndpoint<R> {
    pub fn new(service: MasterService<R>) -> Self {
        Self {
            service,
            codec: JsonCodec::default(),
        }
    }
}

impl<R> MasterEndpoint<R>
where
    R: SessionRepository + Clone + Send + Sync + 'static,
{
    pub async fn serve(self, server: ServerTransport) -> Result<(), Error> {
        loop {
            let connection = server.accept().await.map_err(|error| {
                master_err!(Transport, "master failed to accept a client", error,)
            })?;
            let endpoint = self.clone();
            runtime_base::tokio::spawn(async move {
                let _ = endpoint.serve_connection(connection).await;
            });
        }
    }

    pub async fn serve_once(self, server: ServerTransport) -> Result<(), Error> {
        let connection = server
            .accept()
            .await
            .map_err(|error| master_err!(Transport, "master failed to accept a client", error,))?;
        self.serve_connection(connection).await
    }

    async fn serve_connection(&self, mut connection: ServerConnection) -> Result<(), Error> {
        let config = ServerConfig::development().map_err(|error| {
            master_err!(SecureChannel, "failed to configure secure channel", error,)
        })?;
        let mut handshake = ServerHandshake::new(config).map_err(|error| {
            master_err!(SecureChannel, "failed to initialize secure channel", error,)
        })?;
        let first = connection
            .recv()
            .await
            .map_err(|error| master_err!(Transport, "master failed to receive handshake", error,))?
            .ok_or_else(|| master_err!(SecureChannel, "client closed during handshake"))?;
        let response = handshake
            .receive(&first)
            .map_err(
                |error| master_err!(SecureChannel, "master rejected client handshake", error,),
            )?
            .ok_or_else(|| master_err!(SecureChannel, "client sent an incomplete handshake"))?;
        connection
            .send(response.into())
            .await
            .map_err(|error| master_err!(Transport, "master failed to send handshake", error,))?;
        let final_frame = connection
            .recv()
            .await
            .map_err(|error| {
                master_err!(Transport, "master failed to receive final handshake", error,)
            })?
            .ok_or_else(|| master_err!(SecureChannel, "client closed during handshake"))?;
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

        while let Some(bytes) = connection
            .recv()
            .await
            .map_err(|error| master_err!(Transport, "master failed to receive a frame", error,))?
        {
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
            let response = self.handle(frame).await;
            let response = match response {
                Ok(response) => response,
                Err(error) => Frame::new(Message::Error {
                    request_id: None,
                    message: error.to_string(),
                }),
            };
            let plaintext = self
                .codec
                .encode(&response)
                .map_err(|error| master_err!(Codec, "master failed to encode response", error,))?;
            let bytes = channel.encrypt(&plaintext).map_err(|error| {
                master_err!(SecureChannel, "master failed to encrypt response", error,)
            })?;
            connection.send(bytes.into()).await.map_err(|error| {
                master_err!(Transport, "master failed to send a response", error,)
            })?;
        }
        connection
            .close()
            .await
            .map_err(|error| master_err!(Transport, "master failed to close a client", error,))
    }

    async fn handle(&self, frame: Frame) -> Result<Frame, Error> {
        frame
            .validate()
            .map_err(|error| master_err!(Protocol, "master rejected protocol frame", error,))?;
        match frame.message {
            Message::Command(command) => self.handle_command(command).await,
            Message::Resume(request) => self.handle_resume(request).await,
            Message::Event(_) | Message::Sync(_) | Message::Error { .. } => {
                Err(master_err!(Protocol, "message is not a client request"))
            }
        }
    }

    async fn handle_command(&self, command: Command) -> Result<Frame, Error> {
        match command {
            Command::AppendMessage {
                request_id,
                session_id,
                content,
            } => {
                let outcome = self
                    .service
                    .append_message_command(
                        session_id,
                        request_id,
                        Command::AppendMessage {
                            request_id,
                            session_id,
                            content: content.clone(),
                        }
                        .identity(),
                        Timestamp::now_utc(),
                        content,
                    )
                    .await
                    .map_err(|error| {
                        master_err!(Service, "master could not append a message", error,)
                    })?;
                Ok(Frame::new(Message::Event(to_wire_event(&outcome.event))))
            }
            Command::CreateCheckpoint {
                request_id,
                session_id,
                label,
            } => {
                let outcome = self
                    .service
                    .create_checkpoint_command(
                        session_id,
                        request_id,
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
                Ok(Frame::new(Message::Event(to_wire_event(&outcome.event))))
            }
            Command::CompleteSession {
                request_id,
                session_id,
            } => {
                let outcome = self
                    .service
                    .complete_session_command(
                        session_id,
                        request_id,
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
                Ok(Frame::new(Message::Event(to_wire_event(&outcome.event))))
            }
            Command::Resume(request) => self.handle_resume(request).await,
        }
    }

    async fn handle_resume(&self, request: ResumeRequest) -> Result<Frame, Error> {
        let events = self
            .service
            .events(request.session_id)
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

pub fn startup_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    master_err!(Startup, "failed to start or initialize the master", error)
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, MasterEndpoint, open_master, run_master};
}

pub mod re_exports {
    pub use master_services::MasterService;
    pub use session_sqlite::SqliteSessionRepository;
    pub use transport_server::{ServerConnection, ServerTransport};
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::ProjectId;
    use id_base::Id;
    use replica_sqlite::SqliteReplicaStore;
    use runtime_base::tokio;
    use secure_channel::{ClientConfig, ClientHandshake};
    use transport_client::ClientTransport;

    #[test]
    fn rejects_resume_cursors_that_do_not_match_the_log() {
        let session_id = Id::new_v4();
        let mut log = event_log::EventLog::new(session_id);
        log.append(
            Id::new_v4(),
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

    #[tokio::test]
    async fn loopback_client_command_is_processed_and_persisted() {
        let session_id = Id::new_v4();
        let service = open_master("sqlite::memory:").await.unwrap();
        service
            .start_session(session_id, ProjectId::new_v4(), Timestamp::now_utc())
            .await
            .unwrap();

        let server = ServerTransport::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let endpoint = MasterEndpoint::new(service);
        let server_task = tokio::spawn(endpoint.serve_once(server));

        let store = SqliteReplicaStore::connect("sqlite::memory:")
            .await
            .unwrap();
        let verification_store = SqliteReplicaStore::from_pool(store.pool().clone());
        let mut client = client_core::Client::load(store, session_id).await.unwrap();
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
        let mut channel = handshake.finish().unwrap();
        let codec = JsonCodec::default();

        let resume = client.resume_frame(Id::new_v4());
        transport
            .send(
                channel
                    .encrypt(&codec.encode(&resume).unwrap())
                    .unwrap()
                    .into(),
            )
            .await
            .unwrap();
        let sync = codec
            .decode_frame(
                &channel
                    .decrypt(&transport.recv().await.unwrap().unwrap())
                    .unwrap(),
            )
            .unwrap();
        let Message::Sync(sync) = sync.message else {
            panic!("expected sync response");
        };
        assert_eq!(client.apply_sync(sync).await.unwrap(), 1);

        let command = client.append_message_command(Id::new_v4(), "hello");
        transport
            .send(
                channel
                    .encrypt(&codec.encode(&command).unwrap())
                    .unwrap()
                    .into(),
            )
            .await
            .unwrap();
        let event = codec
            .decode_frame(
                &channel
                    .decrypt(&transport.recv().await.unwrap().unwrap())
                    .unwrap(),
            )
            .unwrap();
        let Message::Event(event) = event.message else {
            panic!("expected event response");
        };
        client.apply_received_event(event).await.unwrap();
        assert_eq!(client.snapshot().messages, vec!["hello"]);
        assert_eq!(
            verification_store
                .load_events(session_id)
                .await
                .unwrap()
                .len(),
            2
        );

        transport.close().await.unwrap();
        server_task.await.unwrap().unwrap();
    }
}
