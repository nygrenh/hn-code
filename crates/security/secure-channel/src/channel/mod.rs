use crate::prelude::*;

use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use crypto_base::snow::StatelessTransportState;

use crate::frame::{DATA_HEADER_SIZE, DATA_TAG, MAX_NOISE_MESSAGE, NOISE_TAG_SIZE, decode_data};

/// State shared by both halves; the close flag is channel-wide.
struct Shared {
    transport: StatelessTransportState,
    role: HandshakeRole,
    peer_key: StaticPublicKey,
    handshake_hash: [u8; 32],
    closed: AtomicBool,
}

impl Shared {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn ensure_open(&self) -> Result<(), Error> {
        if self.is_closed() {
            return Err(secure_channel_err!(Closed, "secure channel is closed"));
        }
        Ok(())
    }

    /// Closes the whole channel and returns `error`.
    fn fail<T>(&self, error: Error) -> Result<T, Error> {
        self.close();
        Err(error)
    }
}

/// An established, authenticated Noise channel.
///
/// Use it directly from one task, or call [`SecureChannel::into_halves`] to
/// send and receive from separate tasks. Each direction has its own strict
/// in-order `u64` sequence, which is also the Noise nonce. A replay,
/// reorder, gap, malformed frame or decryption failure closes both halves.
/// All operations are synchronous, bounded and perform no I/O.
pub struct SecureChannel {
    send: SendHalf,
    recv: RecvHalf,
}

impl fmt::Debug for SecureChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SecureChannel")
            .field("send", &self.send)
            .field("recv", &self.recv)
            .finish()
    }
}

impl SecureChannel {
    pub(crate) fn new(
        transport: StatelessTransportState,
        role: HandshakeRole,
        peer_key: StaticPublicKey,
        handshake_hash: [u8; 32],
    ) -> Self {
        let shared = Arc::new(Shared {
            transport,
            role,
            peer_key,
            handshake_hash,
            closed: AtomicBool::new(false),
        });
        Self {
            send: SendHalf {
                shared: Arc::clone(&shared),
                next_sequence: 0,
            },
            recv: RecvHalf {
                shared,
                next_sequence: 0,
            },
        }
    }

    /// Returns the local handshake role.
    pub fn role(&self) -> HandshakeRole {
        self.send.shared.role
    }

    /// Returns the authenticated peer static key.
    pub fn peer_key(&self) -> &StaticPublicKey {
        &self.send.shared.peer_key
    }

    /// Returns the Noise handshake hash, identical on both peers.
    pub fn handshake_hash(&self) -> &[u8; 32] {
        &self.send.shared.handshake_hash
    }

    /// Reports whether the channel is closed.
    pub fn is_closed(&self) -> bool {
        self.send.is_closed()
    }

    /// Closes both directions. Idempotent; performs no I/O.
    pub fn close(&self) {
        self.send.close();
    }

    /// Encrypts one message; see [`SendHalf::encrypt`].
    ///
    /// # Errors
    ///
    /// As [`SendHalf::encrypt`].
    ///
    /// # Panics
    ///
    /// Does not panic.
    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        self.send.encrypt(plaintext)
    }

    /// Decrypts one frame; see [`RecvHalf::decrypt`].
    ///
    /// # Errors
    ///
    /// As [`RecvHalf::decrypt`].
    ///
    /// # Panics
    ///
    /// Does not panic.
    pub fn decrypt(&mut self, frame: &[u8]) -> Result<Vec<u8>, Error> {
        self.recv.decrypt(frame)
    }

    /// Splits the channel into independently owned send and receive halves.
    pub fn into_halves(self) -> (SendHalf, RecvHalf) {
        (self.send, self.recv)
    }
}

/// Outbound half of a [`SecureChannel`]; `Send + Sync`.
pub struct SendHalf {
    shared: Arc<Shared>,
    pub(crate) next_sequence: u64,
}

impl fmt::Debug for SendHalf {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SendHalf")
            .field("role", &self.shared.role)
            .field("next_sequence", &self.next_sequence)
            .field("closed", &self.shared.is_closed())
            .finish_non_exhaustive()
    }
}

impl SendHalf {
    /// Encrypts one plaintext into a data frame of at most [`MAX_DATA_FRAME_SIZE`].
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Closed`]: the channel is closed.
    /// - [`ErrorKind::Oversize`]: `plaintext` exceeds [`MAX_PLAINTEXT_SIZE`];
    ///   rejected before encryption, the channel stays open and no sequence is used.
    /// - [`ErrorKind::SequenceExhausted`]: the send sequence reached its end;
    ///   the channel is closed.
    /// - [`ErrorKind::Encrypt`]: Noise failed; the channel is closed.
    ///
    /// # Panics
    ///
    /// Does not panic.
    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        self.shared.ensure_open()?;
        if plaintext.len() > MAX_PLAINTEXT_SIZE {
            return Err(secure_channel_err!(
                Oversize {
                    limit: MAX_PLAINTEXT_SIZE,
                    actual: plaintext.len()
                },
                "plaintext exceeds the secure-channel limit"
            ));
        }
        let sequence = self.next_sequence;
        // Noise reserves nonce u64::MAX.
        if sequence == u64::MAX {
            return self.shared.fail(secure_channel_err!(
                SequenceExhausted,
                "outbound sequence exhausted"
            ));
        }
        let next = sequence.saturating_add(1);
        let mut frame = vec![0; DATA_HEADER_SIZE + plaintext.len() + NOISE_TAG_SIZE];
        let (header, ciphertext) = frame.split_at_mut(DATA_HEADER_SIZE);
        let (tag, sequence_bytes) = header.split_at_mut(DATA_TAG.len());
        tag.copy_from_slice(DATA_TAG);
        sequence_bytes.copy_from_slice(&sequence.to_be_bytes());
        let length = match self
            .shared
            .transport
            .write_message(sequence, plaintext, ciphertext)
        {
            Ok(length) => length,
            Err(error) => {
                return self.shared.fail(secure_channel_err!(
                    Encrypt,
                    "secure-channel encryption failed",
                    error
                ));
            }
        };
        frame.truncate(DATA_HEADER_SIZE + length);
        self.next_sequence = next;
        Ok(frame)
    }

    /// Reports whether the channel is closed.
    pub fn is_closed(&self) -> bool {
        self.shared.is_closed()
    }

    /// Closes both directions. Idempotent; performs no I/O.
    pub fn close(&self) {
        self.shared.close();
    }

    /// Returns the authenticated peer static key.
    pub fn peer_key(&self) -> &StaticPublicKey {
        &self.shared.peer_key
    }
}

/// Inbound half of a [`SecureChannel`]; `Send + Sync`.
pub struct RecvHalf {
    shared: Arc<Shared>,
    next_sequence: u64,
}

impl fmt::Debug for RecvHalf {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecvHalf")
            .field("role", &self.shared.role)
            .field("next_sequence", &self.next_sequence)
            .field("closed", &self.shared.is_closed())
            .finish_non_exhaustive()
    }
}

impl RecvHalf {
    /// Authenticates and decrypts one data frame; frames must arrive in order.
    ///
    /// The frame is authenticated under its own sequence before ordering is
    /// checked, so [`ErrorKind::Replay`] and [`ErrorKind::OutOfOrder`] only
    /// describe genuine peer frames.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Closed`]: the channel is closed.
    /// - [`ErrorKind::InvalidDataFrame`]: wrong tag or length.
    /// - [`ErrorKind::Decrypt`]: authentication failed.
    /// - [`ErrorKind::Replay`]: sequence below the expected one.
    /// - [`ErrorKind::OutOfOrder`]: sequence above the expected one (reorder or gap).
    ///
    /// Every error except `Closed` closes both halves.
    ///
    /// # Panics
    ///
    /// Does not panic for malformed peer input.
    pub fn decrypt(&mut self, frame: &[u8]) -> Result<Vec<u8>, Error> {
        self.shared.ensure_open()?;
        let (sequence, ciphertext) = match decode_data(frame) {
            Ok(parts) => parts,
            Err(error) => return self.shared.fail(error),
        };
        let mut plaintext = vec![0; ciphertext.len().min(MAX_NOISE_MESSAGE)];
        let length = match self
            .shared
            .transport
            .read_message(sequence, ciphertext, &mut plaintext)
        {
            Ok(length) => length,
            Err(error) => {
                return self.shared.fail(secure_channel_err!(
                    Decrypt,
                    "secure-channel decryption failed",
                    error
                ));
            }
        };
        let expected = self.next_sequence;
        if sequence < expected {
            return self.shared.fail(secure_channel_err!(
                Replay {
                    expected,
                    actual: sequence
                },
                "secure-channel frame was replayed"
            ));
        }
        if sequence > expected {
            return self.shared.fail(secure_channel_err!(
                OutOfOrder {
                    expected,
                    actual: sequence
                },
                "secure-channel frame arrived out of order"
            ));
        }
        // Decryption rejects nonce u64::MAX, so this cannot overflow.
        self.next_sequence = expected.saturating_add(1);
        plaintext.truncate(length);
        Ok(plaintext)
    }

    /// Reports whether the channel is closed.
    pub fn is_closed(&self) -> bool {
        self.shared.is_closed()
    }

    /// Closes both directions. Idempotent; performs no I/O.
    pub fn close(&self) {
        self.shared.close();
    }

    /// Returns the authenticated peer static key.
    pub fn peer_key(&self) -> &StaticPublicKey {
        &self.shared.peer_key
    }
}
