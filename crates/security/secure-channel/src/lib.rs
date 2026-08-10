#![forbid(unsafe_code)]

use std::{fmt, sync::Arc};

use crypto::{NOISE_PROTOCOL, NoiseKeyPair};

const FRAME_VERSION: u8 = 1;
const HANDSHAKE_TAG: &[u8; 4] = b"TAUH";
const DATA_TAG: &[u8; 4] = b"TAUD";
const SEQUENCE_SIZE: usize = std::mem::size_of::<u64>();
const NOISE_TAG_SIZE: usize = 16;
const MAX_NOISE_MESSAGE: usize = 65_535;
const HANDSHAKE_HEADER_SIZE: usize = HANDSHAKE_TAG.len() + 1;
const DATA_HEADER_SIZE: usize = DATA_TAG.len();
/// Maximum plaintext payload accepted by [`SecureChannel::encrypt`].
pub const MAX_PLAINTEXT_SIZE: usize = MAX_NOISE_MESSAGE - NOISE_TAG_SIZE - SEQUENCE_SIZE;
/// Maximum encoded handshake frame, including its Tau header.
pub const MAX_HANDSHAKE_FRAME_SIZE: usize = HANDSHAKE_HEADER_SIZE + MAX_NOISE_MESSAGE;
/// Maximum encoded data frame, including its Tau header.
pub const MAX_DATA_FRAME_SIZE: usize = DATA_HEADER_SIZE + MAX_NOISE_MESSAGE;

error_base::define_error!(
    Error,
    ErrorKind,
    secure_channel_err {
        InvalidConfiguration,
        InvalidHandshakeFrame,
        Handshake,
        Authentication,
        NotReady,
        Encrypt,
        Decrypt,
        InvalidDataFrame,
        Replay,
        OutOfOrder,
        SequenceExhausted,
        Closed
    }
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandshakeRole {
    Client,
    Server,
}

/// The authenticated Noise static key for the peer on an established channel.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PeerIdentity(Vec<u8>);

impl PeerIdentity {
    /// Returns the authenticated peer's public Noise static key.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Endpoint authentication hook. The current development compositions leave
/// this unset, which provides encryption but does not authenticate the peer's
/// long-term identity. Persistent compositions should pin the returned peer
/// identity or provide this hook from their trust store.
pub trait PeerAuthenticator: Send + Sync {
    /// Authenticates a peer during handshake finalization.
    ///
    /// Implementations run synchronously on the caller's thread. They must
    /// not retain or mutate the borrowed key and hash after this call. A
    /// returned error prevents the channel from being established; the
    /// consuming handshake is not reusable after that failure.
    ///
    /// # Errors
    ///
    /// Returns an implementation-defined [`Error`] when the peer is not
    /// trusted or the authenticator cannot complete its check. The source
    /// error and category are preserved by the caller's error translation.
    ///
    /// # Panics
    ///
    /// Panics are implementation-defined; the channel does not catch panics
    /// from an authenticator.
    fn authenticate(
        &self,
        role: HandshakeRole,
        remote_static_key: &[u8],
        handshake_hash: &[u8],
    ) -> Result<(), Error>;
}

pub type Authenticator = Arc<dyn PeerAuthenticator>;

/// Validated client-side configuration for a Noise XX channel.
#[derive(Clone)]
pub struct ClientConfig {
    static_key: NoiseKeyPair,
    expected_server_static_key: Option<Vec<u8>>,
    prologue: Vec<u8>,
    authenticator: Option<Authenticator>,
    allow_unauthenticated_peer: bool,
}

impl ClientConfig {
    /// Creates a client configuration from a validated Noise identity.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] if the identity does not
    /// contain 32-byte Noise keys.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for invalid key material.
    pub fn new(static_key: NoiseKeyPair) -> Result<Self, Error> {
        validate_keypair(&static_key)?;
        Ok(Self {
            static_key,
            expected_server_static_key: None,
            prologue: Vec::new(),
            authenticator: None,
            allow_unauthenticated_peer: false,
        })
    }

    /// Creates a development configuration using generated key material.
    ///
    /// This enables unauthenticated peer mode and is intended only for local
    /// development and loopback fixtures.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] when key generation or
    /// Noise configuration fails. No configuration is returned on error.
    ///
    /// # Panics
    ///
    /// This method does not panic for entropy or Noise configuration errors.
    pub fn development() -> Result<Self, Error> {
        Ok(
            Self::new(crypto::generate_noise_keypair().map_err(crypto_error)?)?
                .allow_unauthenticated_for_development(),
        )
    }

    /// Returns the configured local Noise identity.
    pub fn static_key(&self) -> &NoiseKeyPair {
        &self.static_key
    }

    /// Pins the server's Noise static key before a client handshake finishes.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] when `key` is not a
    /// 32-byte Noise static key. A client must call this method or install an
    /// authenticator unless it explicitly opts into development mode.
    ///
    /// # Panics
    ///
    /// This builder does not panic for invalid key material.
    pub fn expected_server_static_key(mut self, key: Vec<u8>) -> Result<Self, Error> {
        validate_static_key(&key)?;
        self.expected_server_static_key = Some(key);
        Ok(self)
    }

    /// Installs a synchronous peer authenticator.
    ///
    /// The authenticator is called during [`ClientHandshake::finish`]. This
    /// builder does not perform I/O or authentication itself.
    pub fn authenticator(mut self, authenticator: Authenticator) -> Self {
        self.authenticator = Some(authenticator);
        self
    }

    /// Explicitly permits an unauthenticated peer for local development.
    ///
    /// Production clients must configure an expected server key or an
    /// authenticator before finishing the handshake. This opt-in exists only
    /// for loopback fixtures and development compositions.
    pub fn allow_unauthenticated_for_development(mut self) -> Self {
        self.allow_unauthenticated_peer = true;
        self
    }

    /// Sets the Noise prologue used by the handshake.
    ///
    /// The bytes are copied into the configuration and are not validated by
    /// this builder. A mismatch causes handshake failure during use.
    pub fn prologue(mut self, prologue: Vec<u8>) -> Self {
        self.prologue = prologue;
        self
    }
}

impl fmt::Debug for ClientConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientConfig")
            .field("static_key", &"<redacted>")
            .field(
                "expected_server_static_key",
                &self
                    .expected_server_static_key
                    .as_ref()
                    .map(|_| "<redacted>"),
            )
            .field("prologue_len", &self.prologue.len())
            .field("has_authenticator", &self.authenticator.is_some())
            .field(
                "allow_unauthenticated_peer",
                &self.allow_unauthenticated_peer,
            )
            .finish()
    }
}

/// Validated server-side configuration for a Noise XX channel.
#[derive(Clone)]
pub struct ServerConfig {
    static_key: NoiseKeyPair,
    expected_client_static_key: Option<Vec<u8>>,
    prologue: Vec<u8>,
    authenticator: Option<Authenticator>,
}

impl ServerConfig {
    /// Creates a server configuration from a validated Noise identity.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] if the identity does not
    /// contain 32-byte Noise keys.
    ///
    /// # Panics
    ///
    /// This constructor does not panic for invalid key material.
    pub fn new(static_key: NoiseKeyPair) -> Result<Self, Error> {
        validate_keypair(&static_key)?;
        Ok(Self {
            static_key,
            expected_client_static_key: None,
            prologue: Vec::new(),
            authenticator: None,
        })
    }

    /// Creates a development configuration from generated server key material.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] when key generation or
    /// Noise configuration fails. No configuration is returned on error.
    ///
    /// # Panics
    ///
    /// This method does not panic for entropy or Noise configuration errors.
    pub fn development() -> Result<Self, Error> {
        Self::new(crypto::generate_noise_keypair().map_err(crypto_error)?)
    }

    /// Returns the configured local Noise identity.
    pub fn static_key(&self) -> &NoiseKeyPair {
        &self.static_key
    }

    /// Pins the client's Noise static key for server-side authentication.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] when `key` is not a
    /// 32-byte Noise static key. The configuration is returned unchanged on
    /// error.
    ///
    /// # Panics
    ///
    /// This builder does not panic for invalid key material.
    pub fn expected_client_static_key(mut self, key: Vec<u8>) -> Result<Self, Error> {
        validate_static_key(&key)?;
        self.expected_client_static_key = Some(key);
        Ok(self)
    }

    /// Installs a synchronous server-side peer authenticator.
    ///
    /// The authenticator is called during [`ServerHandshake::finish`]. This
    /// builder does not perform I/O or authentication itself.
    pub fn authenticator(mut self, authenticator: Authenticator) -> Self {
        self.authenticator = Some(authenticator);
        self
    }

    /// Sets the Noise prologue used by the handshake.
    ///
    /// The bytes are copied into the configuration and are not validated by
    /// this builder. A mismatch causes handshake failure during use.
    pub fn prologue(mut self, prologue: Vec<u8>) -> Self {
        self.prologue = prologue;
        self
    }
}

impl fmt::Debug for ServerConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerConfig")
            .field("static_key", &"<redacted>")
            .field(
                "expected_client_static_key",
                &self
                    .expected_client_static_key
                    .as_ref()
                    .map(|_| "<redacted>"),
            )
            .field("prologue_len", &self.prologue.len())
            .field("has_authenticator", &self.authenticator.is_some())
            .finish()
    }
}

/// Stateful client side of a Noise XX handshake.
///
/// Handshake methods are synchronous and perform bounded CPU and allocation
/// work only; they do not perform I/O or own a deadline. On a malformed frame,
/// Noise error, or authenticator failure, callers should discard the
/// handshake because the underlying state may have advanced before the error.
pub struct ClientHandshake {
    state: crypto_base::snow::HandshakeState,
    config: ClientConfig,
    started: bool,
}

impl fmt::Debug for ClientHandshake {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientHandshake")
            .field("started", &self.started)
            .field("handshake_finished", &self.state.is_handshake_finished())
            .finish()
    }
}

impl ClientHandshake {
    /// Creates a client handshake from validated configuration.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] when the Noise state cannot
    /// be built. The configuration is consumed and no handshake is returned
    /// on error.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid configuration.
    pub fn new(config: ClientConfig) -> Result<Self, Error> {
        let state = build_state(&config.static_key, &config.prologue, true, None)?;
        Ok(Self {
            state,
            config,
            started: false,
        })
    }

    /// Produces the first Noise XX handshake frame.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidHandshakeFrame`] if called more than once,
    /// or [`ErrorKind::Handshake`] if Noise cannot produce the frame. A
    /// successful call marks the handshake started; after an error callers
    /// should discard it because the state may be partially advanced.
    ///
    /// # Panics
    ///
    /// This method does not panic for an invalid lifecycle state or Noise
    /// failure.
    pub fn start(&mut self) -> Result<Vec<u8>, Error> {
        if self.started {
            return Err(secure_channel_err!(
                InvalidHandshakeFrame,
                "handshake already started"
            ));
        }
        self.started = true;
        write_handshake(&mut self.state, &[])
    }

    /// Consumes the server handshake frame. The returned frame is the final
    /// client handshake message and must be sent before `finish`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidHandshakeFrame`] when the lifecycle or
    /// frame header is invalid, or [`ErrorKind::Handshake`] when Noise rejects
    /// the message or cannot write the response. The handshake may have
    /// advanced before a Noise error; discard it after any error.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed peer input.
    pub fn receive(&mut self, frame: impl AsRef<[u8]>) -> Result<Option<Vec<u8>>, Error> {
        if !self.started {
            return Err(secure_channel_err!(
                InvalidHandshakeFrame,
                "handshake has not started"
            ));
        }
        let payload = decode_handshake(frame.as_ref())?;
        let mut plaintext = vec![0; MAX_NOISE_MESSAGE];
        self.state
            .read_message(payload, &mut plaintext)
            .map_err(|error| {
                secure_channel_err!(Handshake, "Noise handshake read failed", error,)
            })?;
        if self.state.is_handshake_finished() {
            return Err(secure_channel_err!(
                InvalidHandshakeFrame,
                "unexpected final handshake frame"
            ));
        }
        write_handshake(&mut self.state, &[]).map(Some)
    }

    /// Finishes the client handshake and establishes an encrypted channel.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotReady`] when the handshake is incomplete,
    /// [`ErrorKind::Authentication`] when the peer identity or authenticator
    /// check fails, or [`ErrorKind::Handshake`] when Noise cannot enter
    /// transport mode. The handshake is consumed on every path and cannot be
    /// retried after an error.
    ///
    /// # Panics
    ///
    /// This method does not panic for an incomplete or unauthenticated
    /// handshake. An installed authenticator may panic according to its own
    /// contract.
    pub fn finish(self) -> Result<SecureChannel, Error> {
        finish_state(
            self.state,
            HandshakeRole::Client,
            self.config.expected_server_static_key.as_deref(),
            self.config.authenticator.as_ref(),
            !self.config.allow_unauthenticated_peer,
        )
    }
}

/// Stateful server side of a Noise XX handshake.
///
/// Methods are synchronous and perform bounded CPU and allocation work only;
/// they do not perform I/O or own a deadline. Discard this handshake after a
/// malformed frame, Noise failure, or authenticator failure because the
/// underlying state may have advanced before the error.
pub struct ServerHandshake {
    state: crypto_base::snow::HandshakeState,
    config: ServerConfig,
}

impl fmt::Debug for ServerHandshake {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerHandshake")
            .field("handshake_finished", &self.state.is_handshake_finished())
            .finish()
    }
}

impl ServerHandshake {
    /// Creates a server handshake from validated configuration.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] when the Noise state cannot
    /// be built. The configuration is consumed and no handshake is returned
    /// on error.
    ///
    /// # Panics
    ///
    /// This method does not panic for invalid configuration.
    pub fn new(config: ServerConfig) -> Result<Self, Error> {
        let state = build_state(&config.static_key, &config.prologue, false, None)?;
        Ok(Self { state, config })
    }

    /// Consumes a client handshake frame. The first call returns the server
    /// response; the second call consumes the client's final message and
    /// returns `None`.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidHandshakeFrame`] for malformed framing or
    /// [`ErrorKind::Handshake`] when Noise rejects or cannot produce a
    /// message. The handshake may have advanced before a Noise error; discard
    /// it after any error.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed peer input.
    pub fn receive(&mut self, frame: impl AsRef<[u8]>) -> Result<Option<Vec<u8>>, Error> {
        let payload = decode_handshake(frame.as_ref())?;
        let mut plaintext = vec![0; MAX_NOISE_MESSAGE];
        self.state
            .read_message(payload, &mut plaintext)
            .map_err(|error| {
                secure_channel_err!(Handshake, "Noise handshake read failed", error,)
            })?;
        if self.state.is_handshake_finished() {
            return Ok(None);
        }
        write_handshake(&mut self.state, &[]).map(Some)
    }

    /// Finishes the server handshake and establishes an encrypted channel.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotReady`] when the handshake is incomplete,
    /// [`ErrorKind::Authentication`] when the peer identity or authenticator
    /// check fails, or [`ErrorKind::Handshake`] when Noise cannot enter
    /// transport mode. The handshake is consumed on every path and cannot be
    /// retried after an error.
    ///
    /// # Panics
    ///
    /// This method does not panic for an incomplete or unauthenticated
    /// handshake. An installed authenticator may panic according to its own
    /// contract.
    pub fn finish(self) -> Result<SecureChannel, Error> {
        finish_state(
            self.state,
            HandshakeRole::Server,
            self.config.expected_client_static_key.as_deref(),
            self.config.authenticator.as_ref(),
            false,
        )
    }
}

/// Established authenticated and encrypted Noise transport state.
///
/// The channel is synchronous, bounded by [`MAX_PLAINTEXT_SIZE`] and the
/// encoded frame constants, and does not perform I/O or own a deadline. An
/// invalid frame, decryption failure, or ordering failure closes the channel;
/// callers must not reuse it after such an error except to observe
/// [`SecureChannel::is_closed`].
pub struct SecureChannel {
    state: crypto_base::snow::TransportState,
    role: HandshakeRole,
    peer_identity: PeerIdentity,
    next_send_sequence: u64,
    next_receive_sequence: u64,
    closed: bool,
}

impl fmt::Debug for SecureChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SecureChannel")
            .field("role", &self.role)
            .field("peer_identity", &"<redacted>")
            .field("next_send_sequence", &self.next_send_sequence)
            .field("next_receive_sequence", &self.next_receive_sequence)
            .field("closed", &self.closed)
            .finish()
    }
}

impl SecureChannel {
    /// Returns the local role used to establish this channel.
    pub fn role(&self) -> HandshakeRole {
        self.role
    }

    /// Returns the authenticated peer identity.
    pub fn peer_identity(&self) -> &PeerIdentity {
        &self.peer_identity
    }

    /// Reports whether this channel is terminally closed.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Encrypts one plaintext payload into a bounded Tau data frame.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Closed`] when the channel is closed,
    /// [`ErrorKind::Encrypt`] when the plaintext exceeds the limit or Noise
    /// fails, or [`ErrorKind::SequenceExhausted`] when the application
    /// sequence cannot advance. Oversized input and sequence exhaustion leave
    /// the channel open; a Noise write failure closes it. The send sequence is
    /// reserved before encryption, so callers should discard the channel when
    /// any encryption error is returned.
    ///
    /// # Panics
    ///
    /// This method does not panic for oversized input, closed state, or Noise
    /// failures.
    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        if self.closed {
            return Err(secure_channel_err!(Closed, "secure channel is closed"));
        }
        if plaintext.len() > MAX_PLAINTEXT_SIZE {
            return Err(secure_channel_err!(
                Encrypt,
                "plaintext exceeds secure-channel limit"
            ));
        }
        let sequence = self.next_send_sequence;
        self.next_send_sequence = sequence
            .checked_add(1)
            .ok_or_else(|| secure_channel_err!(SequenceExhausted, "outbound sequence exhausted"))?;
        let mut input = Vec::with_capacity(SEQUENCE_SIZE + plaintext.len());
        input.extend_from_slice(&sequence.to_be_bytes());
        input.extend_from_slice(plaintext);
        let mut encrypted = vec![0; input.len() + NOISE_TAG_SIZE];
        let length = match self.state.write_message(&input, &mut encrypted) {
            Ok(length) => length,
            Err(error) => {
                self.closed = true;
                return Err(secure_channel_err!(
                    Encrypt,
                    "secure-channel encryption failed",
                    error,
                ));
            }
        };
        encrypted.truncate(length);
        let mut frame = Vec::with_capacity(DATA_TAG.len() + encrypted.len());
        frame.extend_from_slice(DATA_TAG);
        frame.extend_from_slice(&encrypted);
        Ok(frame)
    }

    /// Decrypts and validates one Tau data frame in receive order.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Closed`] when already closed,
    /// [`ErrorKind::InvalidDataFrame`] for an invalid frame or payload,
    /// [`ErrorKind::Decrypt`] when Noise rejects the ciphertext,
    /// [`ErrorKind::Replay`] or [`ErrorKind::OutOfOrder`] for an invalid
    /// application sequence, or [`ErrorKind::SequenceExhausted`] when the
    /// receive sequence cannot advance. Invalid framing, decryption, and
    /// ordering errors close the channel; callers must discard it after those
    /// errors. A successful call advances the receive sequence and returns a
    /// newly allocated plaintext.
    ///
    /// # Panics
    ///
    /// This method does not panic for malformed, replayed, out-of-order, or
    /// oversized peer input.
    pub fn decrypt(&mut self, frame: impl AsRef<[u8]>) -> Result<Vec<u8>, Error> {
        if self.closed {
            return Err(secure_channel_err!(Closed, "secure channel is closed"));
        }
        let ciphertext = match frame.as_ref().strip_prefix(DATA_TAG) {
            Some(ciphertext)
                if (NOISE_TAG_SIZE + SEQUENCE_SIZE..=MAX_DATA_FRAME_SIZE - DATA_HEADER_SIZE)
                    .contains(&ciphertext.len()) =>
            {
                ciphertext
            }
            _ => {
                self.closed = true;
                return Err(secure_channel_err!(
                    InvalidDataFrame,
                    "invalid secure-channel frame"
                ));
            }
        };
        let mut plaintext = vec![0; MAX_NOISE_MESSAGE];
        let length = match self.state.read_message(ciphertext, &mut plaintext) {
            Ok(length) => length,
            Err(error) => {
                self.closed = true;
                return Err(secure_channel_err!(
                    Decrypt,
                    "secure-channel decryption failed",
                    error,
                ));
            }
        };
        if length < SEQUENCE_SIZE {
            self.closed = true;
            return Err(secure_channel_err!(
                InvalidDataFrame,
                "secure-channel payload has no sequence"
            ));
        }
        let sequence_bytes = plaintext.get(..SEQUENCE_SIZE).ok_or_else(|| {
            secure_channel_err!(
                InvalidDataFrame,
                "secure-channel payload has no complete sequence"
            )
        })?;
        let sequence_bytes: [u8; SEQUENCE_SIZE] = sequence_bytes.try_into().map_err(|error| {
            secure_channel_err!(
                InvalidDataFrame,
                "secure-channel payload has an invalid sequence",
                error,
            )
        })?;
        let sequence = u64::from_be_bytes(sequence_bytes);
        let expected = self.next_receive_sequence;
        if sequence < expected {
            self.closed = true;
            return Err(secure_channel_err!(
                Replay,
                "secure-channel frame was replayed"
            ));
        }
        if sequence > expected {
            self.closed = true;
            return Err(secure_channel_err!(
                OutOfOrder,
                "secure-channel frame arrived out of order"
            ));
        }
        self.next_receive_sequence = expected
            .checked_add(1)
            .ok_or_else(|| secure_channel_err!(SequenceExhausted, "inbound sequence exhausted"))?;
        let payload = plaintext.get(SEQUENCE_SIZE..length).ok_or_else(|| {
            secure_channel_err!(InvalidDataFrame, "secure-channel payload length is invalid")
        })?;
        Ok(payload.to_vec())
    }

    /// Closes the channel and makes subsequent encryption and decryption fail.
    ///
    /// This operation is idempotent, synchronous, and has no error or
    /// cancellation path. It does not perform I/O or erase the already-held
    /// protocol state.
    pub fn close(&mut self) {
        self.closed = true;
    }
}

fn build_state(
    keypair: &NoiseKeyPair,
    prologue: &[u8],
    initiator: bool,
    remote_static_key: Option<&[u8]>,
) -> Result<crypto_base::snow::HandshakeState, Error> {
    validate_keypair(keypair)?;
    let params = NOISE_PROTOCOL.parse().map_err(|error| {
        secure_channel_err!(InvalidConfiguration, "invalid Noise protocol", error,)
    })?;
    let mut builder = crypto_base::snow::Builder::new(params)
        .local_private_key(keypair.private_key())
        .prologue(prologue);
    if let Some(remote_static_key) = remote_static_key {
        validate_static_key(remote_static_key)?;
        builder = builder.remote_public_key(remote_static_key);
    }
    let state = if initiator {
        builder.build_initiator().map_err(|error| {
            secure_channel_err!(
                InvalidConfiguration,
                "failed to build Noise initiator",
                error,
            )
        })?
    } else {
        builder.build_responder().map_err(|error| {
            secure_channel_err!(
                InvalidConfiguration,
                "failed to build Noise responder",
                error,
            )
        })?
    };
    Ok(state)
}

fn write_handshake(
    state: &mut crypto_base::snow::HandshakeState,
    payload: &[u8],
) -> Result<Vec<u8>, Error> {
    let mut message = vec![0; HANDSHAKE_HEADER_SIZE + MAX_NOISE_MESSAGE];
    let output = message.get_mut(HANDSHAKE_HEADER_SIZE..).ok_or_else(|| {
        secure_channel_err!(Handshake, "Noise handshake output buffer is invalid")
    })?;
    let length = state
        .write_message(payload, output)
        .map_err(|error| secure_channel_err!(Handshake, "Noise handshake write failed", error,))?;
    let mut frame = Vec::with_capacity(HANDSHAKE_HEADER_SIZE + length);
    frame.extend_from_slice(HANDSHAKE_TAG);
    frame.push(FRAME_VERSION);
    let payload = message
        .get(HANDSHAKE_HEADER_SIZE..HANDSHAKE_HEADER_SIZE + length)
        .ok_or_else(|| {
            secure_channel_err!(Handshake, "Noise handshake output length is invalid")
        })?;
    frame.extend_from_slice(payload);
    Ok(frame)
}

fn decode_handshake(frame: &[u8]) -> Result<&[u8], Error> {
    if frame.len() < HANDSHAKE_HEADER_SIZE || frame.len() > MAX_HANDSHAKE_FRAME_SIZE {
        return Err(secure_channel_err!(
            InvalidHandshakeFrame,
            "invalid secure-channel handshake frame"
        ));
    }
    let Some(header) = frame.get(..HANDSHAKE_HEADER_SIZE) else {
        return Err(secure_channel_err!(
            InvalidHandshakeFrame,
            "invalid secure-channel handshake frame"
        ));
    };
    if header.get(..HANDSHAKE_TAG.len()) != Some(HANDSHAKE_TAG.as_slice())
        || header.get(HANDSHAKE_TAG.len()) != Some(&FRAME_VERSION)
    {
        return Err(secure_channel_err!(
            InvalidHandshakeFrame,
            "invalid secure-channel handshake frame"
        ));
    }
    frame.get(HANDSHAKE_HEADER_SIZE..).ok_or_else(|| {
        secure_channel_err!(
            InvalidHandshakeFrame,
            "invalid secure-channel handshake frame"
        )
    })
}

fn finish_state(
    state: crypto_base::snow::HandshakeState,
    role: HandshakeRole,
    expected_remote_static_key: Option<&[u8]>,
    authenticator: Option<&Authenticator>,
    require_peer_authentication: bool,
) -> Result<SecureChannel, Error> {
    if !state.is_handshake_finished() {
        return Err(secure_channel_err!(
            NotReady,
            "Noise handshake is not complete"
        ));
    }
    let remote_static_key = state.get_remote_static().ok_or_else(|| {
        secure_channel_err!(
            Authentication,
            "Noise handshake did not establish peer identity"
        )
    })?;
    if let Some(expected) = expected_remote_static_key
        && expected != remote_static_key
    {
        return Err(secure_channel_err!(
            Authentication,
            "peer static key did not match expectation"
        ));
    }
    if require_peer_authentication
        && expected_remote_static_key.is_none()
        && authenticator.is_none()
    {
        return Err(secure_channel_err!(
            Authentication,
            "client configuration has no peer authentication policy"
        ));
    }
    let peer_identity = PeerIdentity(remote_static_key.to_vec());
    if let Some(authenticator) = authenticator {
        authenticator.authenticate(role, remote_static_key, state.get_handshake_hash())?;
    }
    let state = state.into_transport_mode().map_err(|error| {
        secure_channel_err!(Handshake, "failed to enter Noise transport mode", error,)
    })?;
    Ok(SecureChannel {
        state,
        role,
        peer_identity,
        next_send_sequence: 0,
        next_receive_sequence: 0,
        closed: false,
    })
}

fn validate_static_key(key: &[u8]) -> Result<(), Error> {
    if key.len() != 32 {
        return Err(secure_channel_err!(
            InvalidConfiguration,
            "Noise static keys must contain 32 bytes",
        ));
    }
    Ok(())
}

fn validate_keypair(keypair: &NoiseKeyPair) -> Result<(), Error> {
    validate_static_key(keypair.private_key())?;
    validate_static_key(keypair.public_key())
}

fn crypto_error(error: crypto::Error) -> Error {
    secure_channel_err!(
        InvalidConfiguration,
        "failed to create Noise configuration",
        error,
    )
}

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct RejectAuthenticator;

    type RecordedAuthentication = (HandshakeRole, Vec<u8>, Vec<u8>);

    impl PeerAuthenticator for RejectAuthenticator {
        fn authenticate(
            &self,
            _role: HandshakeRole,
            _remote_static_key: &[u8],
            _handshake_hash: &[u8],
        ) -> Result<(), Error> {
            Err(secure_channel_err!(
                Authentication,
                "test authenticator rejected peer"
            ))
        }
    }

    struct RecordingAuthenticator {
        call: Mutex<Option<RecordedAuthentication>>,
    }

    impl PeerAuthenticator for RecordingAuthenticator {
        fn authenticate(
            &self,
            role: HandshakeRole,
            remote_static_key: &[u8],
            handshake_hash: &[u8],
        ) -> Result<(), Error> {
            *self.call.lock().map_err(|_poison| {
                secure_channel_err!(
                    InvalidConfiguration,
                    "recording authenticator state is poisoned"
                )
            })? = Some((role, remote_static_key.to_vec(), handshake_hash.to_vec()));
            Ok(())
        }
    }

    fn assert_send_sync<T: Send + Sync>() {}

    fn channels() -> (SecureChannel, SecureChannel) {
        let server_config = ServerConfig::development().unwrap();
        let client_config = ClientConfig::development().unwrap();
        let mut client_handshake = ClientHandshake::new(client_config).unwrap();
        let mut server_handshake = ServerHandshake::new(server_config).unwrap();
        let first = client_handshake.start().unwrap();
        let second = server_handshake.receive(&first).unwrap().unwrap();
        let third = client_handshake.receive(&second).unwrap().unwrap();
        assert!(server_handshake.receive(&third).unwrap().is_none());
        (
            client_handshake.finish().unwrap(),
            server_handshake.finish().unwrap(),
        )
    }

    #[test]
    fn encrypted_payload_round_trips_without_exposing_plaintext() {
        let (mut client, mut server) = channels();
        let plaintext = b"protocol bytes";
        let encrypted = client.encrypt(plaintext).unwrap();
        assert_ne!(encrypted, plaintext);
        assert_eq!(server.decrypt(&encrypted).unwrap(), plaintext);
    }

    #[test]
    fn expected_server_identity_is_checked_after_noise_handshake() {
        let server_config = ServerConfig::development().unwrap();
        let expected = server_config.static_key().public_key().to_vec();
        let client_config = ClientConfig::development()
            .unwrap()
            .expected_server_static_key(expected)
            .unwrap();
        let mut client_handshake = ClientHandshake::new(client_config).unwrap();
        let mut server_handshake = ServerHandshake::new(server_config).unwrap();
        let first = client_handshake.start().unwrap();
        let second = server_handshake.receive(&first).unwrap().unwrap();
        let third = client_handshake.receive(&second).unwrap().unwrap();
        assert!(server_handshake.receive(&third).unwrap().is_none());
        client_handshake.finish().unwrap();
        server_handshake.finish().unwrap();
    }

    #[test]
    fn production_client_configuration_rejects_unpinned_peer() {
        let server_config = ServerConfig::development().unwrap();
        let client_config = ClientConfig::new(crypto::generate_noise_keypair().unwrap()).unwrap();
        let mut client_handshake = ClientHandshake::new(client_config).unwrap();
        let mut server_handshake = ServerHandshake::new(server_config).unwrap();
        let first = client_handshake.start().unwrap();
        let second = server_handshake.receive(&first).unwrap().unwrap();
        let third = client_handshake.receive(&second).unwrap().unwrap();
        assert!(server_handshake.receive(&third).unwrap().is_none());

        assert_eq!(
            client_handshake.finish().unwrap_err().kind(),
            ErrorKind::Authentication
        );
    }

    #[test]
    fn established_channel_exposes_authenticated_peer_identity() {
        let server_config = ServerConfig::development().unwrap();
        let server_public_key = server_config.static_key().public_key().to_vec();
        let client_config = ClientConfig::development().unwrap();
        let client_public_key = client_config.static_key().public_key().to_vec();
        let client_config = client_config
            .expected_server_static_key(server_public_key.clone())
            .unwrap();
        let mut client_handshake = ClientHandshake::new(client_config).unwrap();
        let mut server_handshake = ServerHandshake::new(server_config).unwrap();
        let first = client_handshake.start().unwrap();
        let second = server_handshake.receive(&first).unwrap().unwrap();
        let third = client_handshake.receive(&second).unwrap().unwrap();
        assert!(server_handshake.receive(&third).unwrap().is_none());
        let client = client_handshake.finish().unwrap();
        let server = server_handshake.finish().unwrap();
        assert_eq!(client.peer_identity().as_bytes(), server_public_key);
        assert_eq!(server.peer_identity().as_bytes(), client_public_key);
    }

    #[test]
    fn tampering_replay_and_order_errors_are_rejected() {
        let (mut client, mut server) = channels();
        let first = client.encrypt(b"first").unwrap();
        let mut tampered = first.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert_eq!(
            server.decrypt(&tampered).unwrap_err().kind(),
            ErrorKind::Decrypt
        );

        let (mut client, mut server) = channels();
        // Simulate a valid Noise frame whose application sequence skips zero.
        // Noise itself also rejects a skipped transport nonce, so this checks
        // the explicit Tau sequence guard independently.
        client.next_send_sequence = 1;
        let second = client.encrypt(b"second").unwrap();
        assert_eq!(
            server.decrypt(&second).unwrap_err().kind(),
            ErrorKind::OutOfOrder
        );
        assert!(server.is_closed());

        let (mut client, mut server) = channels();
        let first = client.encrypt(b"first").unwrap();
        assert_eq!(server.decrypt(&first).unwrap(), b"first");
        // A fresh authenticated frame with an old application sequence is a
        // replay even though its Noise transport nonce is new.
        client.next_send_sequence = 0;
        let replay = client.encrypt(b"replay").unwrap();
        assert_eq!(
            server.decrypt(&replay).unwrap_err().kind(),
            ErrorKind::Replay
        );
        assert!(server.is_closed());
    }

    #[test]
    fn configuration_debug_is_non_empty_and_redacted() {
        let client = ClientConfig::development()
            .unwrap()
            .expected_server_static_key(vec![0xab; 32])
            .unwrap()
            .prologue(vec![0xcd; 4]);
        let server = ServerConfig::development()
            .unwrap()
            .expected_client_static_key(vec![0xef; 32])
            .unwrap();

        let client_debug = format!("{client:?}");
        let server_debug = format!("{server:?}");
        assert!(client_debug.contains("ClientConfig"));
        assert!(client_debug.contains("redacted"));
        assert!(client_debug.contains("prologue_len"));
        assert!(server_debug.contains("ServerConfig"));
        assert!(server_debug.contains("redacted"));
        assert!(!client_debug.contains("171"));
        assert!(!server_debug.contains("239"));
    }

    #[test]
    fn configuration_builders_reject_invalid_peer_keys() {
        assert_eq!(
            ClientConfig::development()
                .unwrap()
                .expected_server_static_key(vec![0; 31])
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidConfiguration
        );
        assert_eq!(
            ServerConfig::development()
                .unwrap()
                .expected_client_static_key(vec![0; 33])
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidConfiguration
        );
    }

    #[test]
    fn wrong_identity_is_rejected_after_handshake() {
        let server_config = ServerConfig::development().unwrap();
        let client_config = ClientConfig::development()
            .unwrap()
            .expected_server_static_key(vec![0x42; 32])
            .unwrap();
        let mut client_handshake = ClientHandshake::new(client_config).unwrap();
        let mut server_handshake = ServerHandshake::new(server_config).unwrap();
        let first = client_handshake.start().unwrap();
        let second = server_handshake.receive(&first).unwrap().unwrap();
        let third = client_handshake.receive(&second).unwrap().unwrap();
        assert!(server_handshake.receive(&third).unwrap().is_none());

        assert_eq!(
            client_handshake.finish().unwrap_err().kind(),
            ErrorKind::Authentication
        );
    }

    #[test]
    fn rejecting_authenticator_prevents_channel_establishment() {
        let server_config = ServerConfig::development().unwrap();
        let client_config = ClientConfig::development()
            .unwrap()
            .authenticator(Arc::new(RejectAuthenticator));
        let mut client_handshake = ClientHandshake::new(client_config).unwrap();
        let mut server_handshake = ServerHandshake::new(server_config).unwrap();
        let first = client_handshake.start().unwrap();
        let second = server_handshake.receive(&first).unwrap().unwrap();
        let third = client_handshake.receive(&second).unwrap().unwrap();
        assert!(server_handshake.receive(&third).unwrap().is_none());

        assert_eq!(
            client_handshake.finish().unwrap_err().kind(),
            ErrorKind::Authentication
        );
    }

    #[test]
    fn authenticator_receives_role_identity_and_handshake_hash() {
        let authenticator = Arc::new(RecordingAuthenticator {
            call: Mutex::new(None),
        });
        let server_config = ServerConfig::development()
            .unwrap()
            .authenticator(authenticator.clone());
        let client_config = ClientConfig::development().unwrap();
        let mut client_handshake = ClientHandshake::new(client_config).unwrap();
        let mut server_handshake = ServerHandshake::new(server_config).unwrap();
        let first = client_handshake.start().unwrap();
        let second = server_handshake.receive(&first).unwrap().unwrap();
        let third = client_handshake.receive(&second).unwrap().unwrap();
        assert!(server_handshake.receive(&third).unwrap().is_none());
        client_handshake.finish().unwrap();
        server_handshake.finish().unwrap();

        let call = authenticator.call.lock().unwrap();
        let (role, remote_static_key, handshake_hash) = call.as_ref().unwrap();
        assert_eq!(*role, HandshakeRole::Server);
        assert_eq!(remote_static_key.len(), 32);
        assert!(!handshake_hash.is_empty());
    }

    #[test]
    fn malformed_handshake_frames_are_rejected_and_bounded() {
        let server_config = ServerConfig::development().unwrap();
        let mut server_handshake = ServerHandshake::new(server_config).unwrap();
        for frame in [
            Vec::new(),
            b"TAUH".to_vec(),
            b"NOPE\x01payload".to_vec(),
            b"TAUH\x02payload".to_vec(),
            {
                let mut frame = b"TAUH\x01".to_vec();
                frame.resize(HANDSHAKE_HEADER_SIZE + MAX_NOISE_MESSAGE + 1, 0);
                frame
            },
        ] {
            assert_eq!(
                server_handshake.receive(&frame).unwrap_err().kind(),
                ErrorKind::InvalidHandshakeFrame
            );
        }
    }

    #[test]
    fn plaintext_limit_is_inclusive_and_oversize_input_is_rejected() {
        let (mut client, mut server) = channels();
        let exact = vec![0x5a; MAX_PLAINTEXT_SIZE];
        let frame = client.encrypt(&exact).unwrap();
        assert_eq!(server.decrypt(&frame).unwrap(), exact);

        let (mut client, _) = channels();
        let error = client
            .encrypt(&vec![0; MAX_PLAINTEXT_SIZE + 1])
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Encrypt);
        assert!(!client.is_closed());
    }

    #[test]
    fn invalid_data_frame_closes_channel_and_close_failure_is_terminal() {
        let (mut client, mut server) = channels();
        let oversized = {
            let mut frame = DATA_TAG.to_vec();
            frame.resize(DATA_TAG.len() + MAX_NOISE_MESSAGE + 1, 0);
            frame
        };
        assert_eq!(
            server.decrypt(&oversized).unwrap_err().kind(),
            ErrorKind::InvalidDataFrame
        );
        assert!(server.is_closed());
        assert_eq!(
            server
                .decrypt(client.encrypt(b"after failure").unwrap())
                .unwrap_err()
                .kind(),
            ErrorKind::Closed
        );

        server.close();
        assert!(server.is_closed());
        assert_eq!(
            server.encrypt(b"after close").unwrap_err().kind(),
            ErrorKind::Closed
        );
    }

    #[test]
    fn public_security_values_are_send_and_sync() {
        assert_send_sync::<ClientConfig>();
        assert_send_sync::<ServerConfig>();
        assert_send_sync::<ClientHandshake>();
        assert_send_sync::<ServerHandshake>();
        assert_send_sync::<SecureChannel>();
        assert_send_sync::<PeerIdentity>();
        assert_send_sync::<Error>();
    }
}
