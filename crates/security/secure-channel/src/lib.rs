#![forbid(unsafe_code)]
//! Transport-agnostic Noise XX secure channel.
//!
//! Operates on byte messages only: one handshake or data frame in, one out.
//! It owns no I/O, deadlines or protocol framing. An established
//! [`SecureChannel`] splits into a [`SendHalf`] and a [`RecvHalf`] that can
//! run on separate tasks.

pub use channel::{RecvHalf, SecureChannel, SendHalf};
pub use config::{ClientConfig, ServerConfig};
pub use frame::{MAX_DATA_FRAME_SIZE, MAX_HANDSHAKE_FRAME_SIZE, MAX_PLAINTEXT_SIZE};
pub use handshake::{ClientHandshake, HandshakeRole, ServerHandshake};
pub use prologue::{ChannelPrologue, PROLOGUE_LABEL, PROLOGUE_LEN};

error_base::define_error!(
    Error,
    ErrorKind,
    secure_channel_err {
        InvalidConfiguration,
        InvalidHandshakeFrame,
        Handshake,
        PrologueMismatch,
        PeerKeyMismatch,
        NotReady,
        Oversize { limit: usize, actual: usize },
        Encrypt,
        Decrypt,
        InvalidDataFrame,
        Replay { expected: u64, actual: u64 },
        OutOfOrder { expected: u64, actual: u64 },
        SequenceExhausted,
        Closed
    }
);

mod channel;
mod config;
mod frame;
mod handshake;
mod prologue;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
