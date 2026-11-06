//! Bounded raw WebSocket server transport.
//!
//! This layer owns TCP and WebSocket I/O only. Payloads are opaque binary
//! messages of at most [`MAX_MESSAGE_SIZE`] bytes; protocol, crypto, sync and
//! persistence belong to callers, as do heartbeats, idle timers and
//! unpaired-admission caps. Every wait takes a caller-owned deadline.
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
    transport_server_err {
        Bind,
        Accept,
        Send,
        Receive,
        Close,
        Timeout,
        MessageTooLarge { size: usize, max: usize },
        Closed
    }
);

pub use connection::{ServerConnection, ServerConnectionReader, ServerConnectionWriter};
pub use listener::{DEFAULT_MAX_CONNECTIONS, ServerTransport};
pub use transport_base::{
    CloseCause, ConfigError, ConfigErrorKind, MAX_MESSAGE_SIZE, RawMessage, TransportConfig,
};

mod connection;
mod listener;
mod support;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
