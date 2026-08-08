#![forbid(unsafe_code)]

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use codec_json::JsonCodec;
use key_store::{FileKeyStore, KeyStore};
use master_services::MasterService;
use protocol::{Command, Cursor, Frame, Message, PairingResponse, ResumeRequest, SyncResponse};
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
        Pairing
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
    let key_store_path = std::env::var("TAU_KEY_STORE").unwrap_or_else(|_| ".tau/keys".to_owned());
    let key_store = Arc::new(FileKeyStore::new(key_store_path));
    let pairing = std::env::var("TAU_PAIRING_CODE")
        .ok()
        .map(|code| PairingCode::new(code, Duration::from_secs(10 * 60)))
        .transpose()?;
    MasterEndpoint::with_key_store(service, key_store, "master", pairing)?
        .serve(server)
        .await
}

#[derive(Clone)]
pub struct MasterEndpoint<R> {
    service: MasterService<R>,
    codec: JsonCodec,
    security: Arc<SecurityState>,
}

impl<R> MasterEndpoint<R> {
    pub fn new(service: MasterService<R>) -> Self {
        Self {
            service,
            codec: JsonCodec::default(),
            security: Arc::new(SecurityState::development()),
        }
    }

    pub fn with_identity(service: MasterService<R>, identity: NoiseKeyPair) -> Self {
        Self {
            service,
            codec: JsonCodec::default(),
            security: Arc::new(SecurityState::with_identity(identity)),
        }
    }

    pub fn with_key_store(
        service: MasterService<R>,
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
        Ok(Self {
            service,
            codec: JsonCodec::default(),
            security: Arc::new(SecurityState::persistent(
                identity,
                key_store,
                alias,
                trusted_peers,
                pairing,
            )),
        })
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
        let config = self.security.server_config.clone();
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
            let response = self.handle(frame, channel.peer_identity()).await;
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
            Message::Event(_) | Message::Pairing(_) | Message::Sync(_) | Message::Error { .. } => {
                Err(master_err!(Protocol, "message is not a client request"))
            }
        }
    }

    async fn handle_command(&self, command: Command, peer: &PeerIdentity) -> Result<Frame, Error> {
        match command {
            Command::Pair { request_id, code } => self.handle_pair(request_id, code, peer),
            Command::AppendMessage {
                request_id,
                session_id,
                content,
            } => {
                self.security.require_trusted(peer)?;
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
                self.security.require_trusted(peer)?;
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
                self.security.require_trusted(peer)?;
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
            Command::Resume(request) => {
                self.security.require_trusted(peer)?;
                self.handle_resume(request).await
            }
        }
    }

    fn handle_pair(
        &self,
        request_id: id_base::Id,
        code: String,
        peer: &PeerIdentity,
    ) -> Result<Frame, Error> {
        if self.security.is_trusted(peer) {
            return Ok(self.security.pairing_response(request_id, peer));
        }
        let pairing = self
            .security
            .pairing
            .as_ref()
            .ok_or_else(|| master_err!(Pairing, "master pairing is not enabled"))?;
        if !pairing.register(&code, || self.security.trust(peer))? {
            return Err(master_err!(Pairing, "pairing code is invalid or expired"));
        }
        Ok(self.security.pairing_response(request_id, peer))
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

#[derive(Clone)]
pub struct PairingCode {
    state: Arc<Mutex<PairingCodeState>>,
}

struct PairingCodeState {
    code: String,
    expires_at: Instant,
    consumed: bool,
}

impl PairingCode {
    pub fn new(code: impl Into<String>, lifetime: Duration) -> Result<Self, Error> {
        let code = code.into();
        if code.is_empty() || lifetime.is_zero() {
            return Err(master_err!(
                Pairing,
                "pairing code and lifetime are required"
            ));
        }
        Ok(Self {
            state: Arc::new(Mutex::new(PairingCodeState {
                code,
                expires_at: Instant::now() + lifetime,
                consumed: false,
            })),
        })
    }

    fn register(
        &self,
        candidate: &str,
        register: impl FnOnce() -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let mut state = self
            .state
            .lock()
            .expect("pairing state lock is not poisoned");
        if state.consumed || Instant::now() >= state.expires_at {
            return Ok(false);
        }
        if state.code != candidate {
            return Ok(false);
        }
        register()?;
        state.consumed = true;
        Ok(true)
    }
}

struct SecurityState {
    server_config: ServerConfig,
    key_store: Option<Arc<dyn KeyStore>>,
    alias: Option<String>,
    trusted_peers: Mutex<Vec<Vec<u8>>>,
    pairing: Option<PairingCode>,
    enforce_trust: bool,
}

impl SecurityState {
    fn development() -> Self {
        Self {
            server_config: ServerConfig::development()
                .expect("built-in development Noise configuration is valid"),
            key_store: None,
            alias: None,
            trusted_peers: Mutex::new(Vec::new()),
            pairing: None,
            enforce_trust: false,
        }
    }

    fn with_identity(identity: NoiseKeyPair) -> Self {
        Self {
            server_config: ServerConfig {
                static_key: identity,
                expected_client_static_key: None,
                prologue: Vec::new(),
                authenticator: None,
            },
            key_store: None,
            alias: None,
            trusted_peers: Mutex::new(Vec::new()),
            pairing: None,
            enforce_trust: false,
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
            server_config: ServerConfig {
                static_key: identity,
                expected_client_static_key: None,
                prologue: Vec::new(),
                authenticator: None,
            },
            key_store: Some(key_store),
            alias: Some(alias),
            trusted_peers: Mutex::new(trusted_peers),
            pairing,
            enforce_trust: true,
        }
    }

    fn is_trusted(&self, peer: &PeerIdentity) -> bool {
        !self.enforce_trust
            || self
                .trusted_peers
                .lock()
                .expect("trusted peer lock is not poisoned")
                .iter()
                .any(|key| key == peer.as_bytes())
    }

    fn require_trusted(&self, peer: &PeerIdentity) -> Result<(), Error> {
        if self.is_trusted(peer) {
            Ok(())
        } else {
            Err(master_err!(
                Pairing,
                "device is not paired with this master"
            ))
        }
    }

    fn trust(&self, peer: &PeerIdentity) -> Result<(), Error> {
        if let (Some(key_store), Some(alias)) = (&self.key_store, &self.alias) {
            key_store
                .trust_peer(alias, peer.as_bytes())
                .map_err(
                    |error| master_err!(KeyStore, "failed to persist paired device", error,),
                )?;
        }
        self.trusted_peers
            .lock()
            .expect("trusted peer lock is not poisoned")
            .push(peer.as_bytes().to_vec());
        Ok(())
    }

    fn pairing_response(&self, request_id: id_base::Id, peer: &PeerIdentity) -> Frame {
        Frame::new(Message::Pairing(PairingResponse {
            request_id,
            device_static_key: peer.as_bytes().to_vec(),
            master_static_key: self.server_config.static_key.public_key().to_vec(),
        }))
    }
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, MasterEndpoint, PairingCode, open_master, run_master};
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

    #[test]
    fn pairing_code_is_single_use() {
        let pairing = PairingCode::new("123456", Duration::from_secs(60)).unwrap();
        assert!(!pairing.register("654321", || Ok(())).unwrap());
        assert!(pairing.register("123456", || Ok(())).unwrap());
        assert!(!pairing.register("123456", || Ok(())).unwrap());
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
