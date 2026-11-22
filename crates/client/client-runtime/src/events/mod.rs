//! What the runtime tells UIs, through a bounded broadcast.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module defines its own types"
)]
use crate::prelude::*;

use client_state::view::ClientEvent;
use id_base::MasterId;
use tokio::sync::broadcast::{self, error::RecvError, error::TryRecvError};

/// Which local write failed.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum LocalStoreOperation {
    /// Storing the device credential after pairing.
    SaveCredential,
    /// Storing the registry entry after pairing.
    SaveEntry,
    /// Forgetting a removed master.
    Forget,
    /// Reading the registry, a credential or the cache at start.
    Load,
    /// Writing the cache.
    CacheWrite,
    /// Writing the durable outbox.
    OutboxWrite,
    /// Recording Ready or revocation in the registry.
    RegistryWrite,
    /// Refreshing the outbox owner heartbeat.
    Heartbeat,
    /// Claiming outbox entries.
    Claim,
    /// The store queue was full; the write was dropped.
    QueueFull,
}

/// One thing a UI may react to. Current state is always in the snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RuntimeEvent {
    /// An event of the client core. Notifications for the embedder arrive as
    /// [`ClientEvent::Notify`], once per item across reconnects and replay.
    Client(ClientEvent),
    /// This stream fell behind and `missed` events were dropped for it: re-read
    /// the snapshot instead of relying on the events in between.
    Resync {
        /// How many events were skipped.
        missed: u64,
    },
    /// The peer is not the pinned master; the runtime stopped connecting to it.
    WrongMasterKey {
        /// The master.
        master: MasterId,
    },
    /// The device credential and registry entry of a newly paired master are stored.
    CredentialSaved {
        /// The master.
        master: MasterId,
    },
    /// A local read or write failed; the master keeps working for this run.
    LocalStoreFailed {
        /// The master, when the operation concerned one.
        master: Option<MasterId>,
        /// What failed.
        operation: LocalStoreOperation,
        /// The error's safe human message.
        message: String,
    },
    /// A runtime task ended with a failure or panic.
    TaskFailed {
        /// The task's name.
        task: &'static str,
    },
}

/// A bounded event subscription. When this reader falls more than the
/// configured capacity behind, the oldest events are dropped for it and the
/// next item is [`RuntimeEvent::Resync`]; the runtime never waits for readers.
#[derive(Debug)]
pub struct EventStream {
    receiver: Option<broadcast::Receiver<RuntimeEvent>>,
}

impl EventStream {
    pub(crate) fn new(receiver: broadcast::Receiver<RuntimeEvent>) -> Self {
        Self {
            receiver: Some(receiver),
        }
    }

    pub(crate) fn closed() -> Self {
        Self { receiver: None }
    }

    /// The next event; `None` once the runtime has shut down.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe: dropping the future loses no event.
    pub async fn next(&mut self) -> Option<RuntimeEvent> {
        let receiver = self.receiver.as_mut()?;
        match receiver.recv().await {
            Ok(event) => Some(event),
            Err(RecvError::Lagged(missed)) => Some(RuntimeEvent::Resync { missed }),
            Err(RecvError::Closed) => {
                self.receiver = None;
                None
            }
        }
    }

    /// The next event if one is ready, without waiting.
    pub fn try_next(&mut self) -> Option<RuntimeEvent> {
        let receiver = self.receiver.as_mut()?;
        match receiver.try_recv() {
            Ok(event) => Some(event),
            Err(TryRecvError::Lagged(missed)) => Some(RuntimeEvent::Resync { missed }),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Closed) => {
                self.receiver = None;
                None
            }
        }
    }
}
