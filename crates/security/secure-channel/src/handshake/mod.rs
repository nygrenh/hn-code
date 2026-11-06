use crate::prelude::*;

use std::fmt;

use crypto::NOISE_PROTOCOL;
use crypto_base::snow::HandshakeState;

use crate::frame::{MAX_NOISE_MESSAGE, decode_handshake, encode_handshake};

/// Which side of the Noise XX handshake this endpoint plays.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum HandshakeRole {
    /// Initiator: a client device.
    Client,
    /// Responder: the master.
    Server,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Initial,
    AwaitingFirst,
    AwaitingSecond,
    AwaitingThird,
    Finished,
    Failed,
}

/// Client side of a Noise XX handshake (three messages).
///
/// Methods are synchronous, bounded CPU work with no I/O. The caller owns
/// the handshake deadline (S3-2 §1.2: 10 s for all three messages). Any
/// error poisons the handshake: later calls fail and no channel can be built.
pub struct ClientHandshake {
    state: HandshakeState,
    pinned_master_key: StaticPublicKey,
    step: Step,
}

impl fmt::Debug for ClientHandshake {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientHandshake")
            .field("step", &self.step)
            .field("pinned_master_key", &self.pinned_master_key)
            .finish_non_exhaustive()
    }
}

impl ClientHandshake {
    /// Creates a client handshake.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] when the Noise state
    /// cannot be built. No handshake is returned on error.
    ///
    /// # Panics
    ///
    /// Does not panic.
    pub fn new(config: ClientConfig) -> Result<Self, Error> {
        let state = build_state(
            config.device_key(),
            config.prologue(),
            HandshakeRole::Client,
        )?;
        Ok(Self {
            state,
            pinned_master_key: *config.pinned_master_key(),
            step: Step::Initial,
        })
    }

    /// Produces handshake message 1.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidHandshakeFrame`] when called out of order
    /// and [`ErrorKind::Handshake`] when Noise fails. Errors poison the handshake.
    ///
    /// # Panics
    ///
    /// Does not panic.
    pub fn start(&mut self) -> Result<Vec<u8>, Error> {
        let result = self.expect_step(Step::Initial).and_then(|()| {
            let message = write_message(&mut self.state)?;
            self.step = Step::AwaitingSecond;
            Ok(message)
        });
        self.poison_on_error(result)
    }

    /// Consumes message 2, checks the master key against the pin and returns message 3.
    ///
    /// The pin is checked before message 3 is written, so a wrong master
    /// never receives this device's static key.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidHandshakeFrame`] for bad framing, order or
    /// a non-empty payload; [`ErrorKind::PrologueMismatch`] when message 2
    /// fails authentication (the master bound a different `MasterId`, or the
    /// message was altered); [`ErrorKind::PeerKeyMismatch`] when the master
    /// key differs from the pin; [`ErrorKind::Handshake`] for other Noise
    /// failures. Errors poison the handshake.
    ///
    /// # Panics
    ///
    /// Does not panic for malformed peer input.
    pub fn receive(&mut self, frame: &[u8]) -> Result<Vec<u8>, Error> {
        let result = self.expect_step(Step::AwaitingSecond).and_then(|()| {
            read_message(&mut self.state, frame)?;
            check_pin(&self.state, Some(&self.pinned_master_key))?;
            let message = write_message(&mut self.state)?;
            self.step = Step::Finished;
            Ok(message)
        });
        self.poison_on_error(result)
    }

    /// Establishes the channel after message 3 was produced.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotReady`] before [`ClientHandshake::receive`]
    /// succeeded, [`ErrorKind::Handshake`] after an earlier failure or when
    /// Noise cannot enter transport mode. The handshake is consumed.
    ///
    /// # Panics
    ///
    /// Does not panic.
    pub fn finish(self) -> Result<SecureChannel, Error> {
        finish(self.state, self.step, HandshakeRole::Client)
    }

    fn expect_step(&self, expected: Step) -> Result<(), Error> {
        expect_step(self.step, expected)
    }

    fn poison_on_error<T>(&mut self, result: Result<T, Error>) -> Result<T, Error> {
        if result.is_err() {
            self.step = Step::Failed;
        }
        result
    }
}

/// Server (master) side of a Noise XX handshake.
///
/// Same execution and poisoning contract as [`ClientHandshake`].
pub struct ServerHandshake {
    state: HandshakeState,
    pinned_client_key: Option<StaticPublicKey>,
    step: Step,
}

impl fmt::Debug for ServerHandshake {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerHandshake")
            .field("step", &self.step)
            .field("pinned_client_key", &self.pinned_client_key)
            .finish_non_exhaustive()
    }
}

impl ServerHandshake {
    /// Creates a server handshake.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] when the Noise state
    /// cannot be built. No handshake is returned on error.
    ///
    /// # Panics
    ///
    /// Does not panic.
    pub fn new(config: ServerConfig) -> Result<Self, Error> {
        let state = build_state(
            config.master_key(),
            config.prologue(),
            HandshakeRole::Server,
        )?;
        Ok(Self {
            state,
            pinned_client_key: config.pinned_client_key().copied(),
            step: Step::AwaitingFirst,
        })
    }

    /// Consumes a client message: message 1 returns `Some(message 2)`,
    /// message 3 returns `None` and completes the handshake.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidHandshakeFrame`] for bad framing, order or
    /// a non-empty payload; [`ErrorKind::PrologueMismatch`] when message 3
    /// fails authentication; [`ErrorKind::PeerKeyMismatch`] when a pinned
    /// client key differs; [`ErrorKind::Handshake`] for other Noise
    /// failures. Errors poison the handshake.
    ///
    /// # Panics
    ///
    /// Does not panic for malformed peer input.
    pub fn receive(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        let result = match self.step {
            Step::AwaitingFirst => read_message(&mut self.state, frame)
                .and_then(|()| write_message(&mut self.state))
                .map(|message| {
                    self.step = Step::AwaitingThird;
                    Some(message)
                }),
            Step::AwaitingThird => read_message(&mut self.state, frame)
                .and_then(|()| check_pin(&self.state, self.pinned_client_key.as_ref()))
                .map(|()| {
                    self.step = Step::Finished;
                    None
                }),
            step => expect_step(step, Step::AwaitingFirst).map(|()| None),
        };
        if result.is_err() {
            self.step = Step::Failed;
        }
        result
    }

    /// Establishes the channel after message 3 was consumed.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotReady`] before message 3 was consumed and
    /// [`ErrorKind::Handshake`] after an earlier failure or when Noise cannot
    /// enter transport mode. The handshake is consumed.
    ///
    /// # Panics
    ///
    /// Does not panic.
    pub fn finish(self) -> Result<SecureChannel, Error> {
        finish(self.state, self.step, HandshakeRole::Server)
    }
}

fn expect_step(actual: Step, expected: Step) -> Result<(), Error> {
    match actual {
        Step::Failed => Err(secure_channel_err!(Handshake, "handshake already failed")),
        actual if actual == expected => Ok(()),
        _ => Err(secure_channel_err!(
            InvalidHandshakeFrame,
            "handshake message out of order"
        )),
    }
}

fn build_state(
    keypair: &NoiseKeyPair,
    prologue: &ChannelPrologue,
    role: HandshakeRole,
) -> Result<HandshakeState, Error> {
    let params = NOISE_PROTOCOL.parse().map_err(|error| {
        secure_channel_err!(InvalidConfiguration, "invalid noise protocol", error)
    })?;
    let builder = crypto_base::snow::Builder::new(params)
        .local_private_key(keypair.private_key())
        .prologue(prologue.as_bytes());
    let state = match role {
        HandshakeRole::Client => builder.build_initiator(),
        HandshakeRole::Server => builder.build_responder(),
    };
    state.map_err(|error| {
        secure_channel_err!(
            InvalidConfiguration,
            "failed to build noise handshake",
            error
        )
    })
}

fn write_message(state: &mut HandshakeState) -> Result<Vec<u8>, Error> {
    let mut message = vec![0; MAX_NOISE_MESSAGE];
    let length = state
        .write_message(&[], &mut message)
        .map_err(|error| secure_channel_err!(Handshake, "noise handshake write failed", error))?;
    message.truncate(length);
    Ok(encode_handshake(&message))
}

fn read_message(state: &mut HandshakeState, frame: &[u8]) -> Result<(), Error> {
    let message = decode_handshake(frame)?;
    let mut payload = vec![0; MAX_NOISE_MESSAGE];
    let length = state.read_message(message, &mut payload).map_err(|error| {
        if matches!(error, crypto_base::snow::Error::Decrypt) {
            secure_channel_err!(
                PrologueMismatch,
                "handshake message failed authentication",
                error
            )
        } else {
            secure_channel_err!(Handshake, "noise handshake read failed", error)
        }
    })?;
    if length != 0 {
        return Err(secure_channel_err!(
            InvalidHandshakeFrame,
            "handshake payload must be empty"
        ));
    }
    Ok(())
}

fn check_pin(state: &HandshakeState, pinned: Option<&StaticPublicKey>) -> Result<(), Error> {
    let remote = remote_static_key(state)?;
    match pinned {
        Some(pinned) if *pinned != remote => Err(secure_channel_err!(
            PeerKeyMismatch,
            "peer static key does not match the pinned key"
        )),
        _ => Ok(()),
    }
}

fn remote_static_key(state: &HandshakeState) -> Result<StaticPublicKey, Error> {
    let remote = state.get_remote_static().ok_or_else(|| {
        secure_channel_err!(Handshake, "handshake did not reveal the peer static key")
    })?;
    StaticPublicKey::try_from(remote).map_err(|error| {
        secure_channel_err!(Handshake, "peer static key has an invalid length", error)
    })
}

fn finish(state: HandshakeState, step: Step, role: HandshakeRole) -> Result<SecureChannel, Error> {
    match step {
        Step::Finished => {}
        Step::Failed => {
            return Err(secure_channel_err!(Handshake, "handshake already failed"));
        }
        _ => {
            return Err(secure_channel_err!(
                NotReady,
                "noise handshake is not complete"
            ));
        }
    }
    let peer_key = remote_static_key(&state)?;
    let mut handshake_hash = [0; 32];
    for (target, source) in handshake_hash.iter_mut().zip(state.get_handshake_hash()) {
        *target = *source;
    }
    let transport = state.into_stateless_transport_mode().map_err(|error| {
        secure_channel_err!(Handshake, "failed to enter noise transport mode", error)
    })?;
    Ok(SecureChannel::new(
        transport,
        role,
        peer_key,
        handshake_hash,
    ))
}
