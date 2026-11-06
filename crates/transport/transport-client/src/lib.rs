//! Bounded raw WebSocket client transport.
//!
//! This layer owns I/O and WebSocket framing only. Payloads are opaque binary
//! messages of at most [`MAX_MESSAGE_SIZE`] bytes; protocol, crypto, sync and
//! persistence belong to callers, as do heartbeats and idle timers. Every wait
//! takes a caller-owned deadline.
//!
//! # Close semantics
//!
//! A connection ends in exactly one terminal [`CloseCause`]: the peer closed,
//! this side closed, or it failed (I/O error, oversize or text message, an
//! interrupted write). A receive timeout is not terminal: no message was
//! consumed and the caller may receive again. A send or close timeout is
//! terminal. Both halves of a split connection share the terminal state.
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    transport_client_err {
        Connect,
        Send,
        Receive,
        Close,
        Timeout,
        MessageTooLarge { size: usize, max: usize },
        Closed
    }
);

pub use connection::{ClientReader, ClientTransport, ClientWriter};
pub use transport_base::{
    CloseCause, ConfigError, ConfigErrorKind, MAX_MESSAGE_SIZE, RawMessage, TransportConfig,
};

mod connection;
mod support;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
