//! Small, dependency-neutral types shared by hn-code's raw transports.
//!
//! Transports carry opaque binary messages bounded by [`MAX_MESSAGE_SIZE`].
//! Heartbeats, idle timers and unpaired-admission caps are endpoint policy,
//! not transport. This crate does not re-export Tokio, tungstenite or futures.
#![forbid(unsafe_code)]

pub use config::{ConfigError, ConfigErrorKind, MAX_MESSAGE_SIZE, TransportConfig};
pub use message::RawMessage;
pub use state::{CloseCause, ConnectionState, TerminalGuard};

mod config;
mod message;
mod state;

pub mod prelude;

pub mod re_exports;

#[cfg(test)]
mod tests;
