//! Runtime bounds and I/O deadlines.
use crate::prelude::*;

use std::time::Duration;

use client_state::ClientConfig;

/// Whether the runtime follows each master's attention feed (S3-1 §3.3).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum AttentionFeed {
    /// Subscribe on every master, replay then live, and emit notifications.
    #[default]
    Follow,
    /// Do not subscribe; one-shot scripting clients need no notifications.
    Off,
}

/// Bounds of the async shell. Protocol deadlines live in [`ClientConfig`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeConfig {
    /// The client core's settings.
    pub client: ClientConfig,
    /// Whether every master's attention feed is followed.
    pub attention: AttentionFeed,
    /// Events buffered per [`crate::EventStream`]; a slower reader gets
    /// [`crate::RuntimeEvent::Resync`] instead of the events it missed.
    pub event_capacity: usize,
    /// UI commands waiting for the state owner; more fail with `Busy`.
    pub command_capacity: usize,
    /// Frames queued per connection; more close that connection.
    pub connection_queue: usize,
    /// Inputs from connection tasks waiting for the state owner; readers wait.
    pub input_capacity: usize,
    /// Masters held at once; each has at most one connection task.
    pub max_masters: usize,
    /// Store writes waiting for the store worker; more are dropped and reported.
    pub store_queue: usize,
    /// Deadline of one WebSocket connect attempt or one frame write.
    pub io_timeout: Duration,
    /// Deadline of the three Noise handshake messages (S3-2 §1.2).
    pub handshake_timeout: Duration,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            client: ClientConfig::default(),
            attention: AttentionFeed::Follow,
            event_capacity: 1024,
            command_capacity: 256,
            connection_queue: 256,
            input_capacity: 1024,
            max_masters: 64,
            store_queue: 1024,
            io_timeout: Duration::from_secs(10),
            handshake_timeout: Duration::from_secs(10),
        }
    }
}

impl RuntimeConfig {
    /// Rejects zero capacities, which would deadlock or drop everything.
    pub(crate) fn validate(&self) -> Result<(), Error> {
        let fields = [
            ("event_capacity", self.event_capacity),
            ("command_capacity", self.command_capacity),
            ("connection_queue", self.connection_queue),
            ("input_capacity", self.input_capacity),
            ("max_masters", self.max_masters),
            ("store_queue", self.store_queue),
        ];
        match fields.into_iter().find(|(_, value)| *value == 0) {
            Some((field, _)) => Err(client_runtime_err!(
                Invalid { field },
                "capacity must be positive"
            )),
            None => Ok(()),
        }
    }
}
