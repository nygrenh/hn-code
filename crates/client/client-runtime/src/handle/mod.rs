//! [`ClientHandle`]: what CLI and GUI hold.
use crate::prelude::*;

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use client_state::view::{Intent, IntentId, PairingTicket};
use crypto::NoiseKeyPair;
use id_base::MasterId;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::credentials::KeyStoreCredentials;
use crate::events::{EventStream, RuntimeEvent};
use crate::registry::Invite;
use crate::snapshot::ClientSnapshot;

/// A request to the state owner.
pub(crate) enum Command {
    Intent(IntentId, Intent),
    SnapshotAfterCommands {
        reply: oneshot::Sender<Arc<ClientSnapshot>>,
    },
    AddMaster {
        record: Box<client_state::RegistryRecord>,
        device: NoiseKeyPair,
        ticket: PairingTicket,
        reply: oneshot::Sender<Result<MasterId, Error>>,
    },
    RemoveMaster {
        master: MasterId,
        reply: oneshot::Sender<Result<(), Error>>,
    },
    Shutdown {
        deadline: Instant,
        reply: oneshot::Sender<Result<(), Error>>,
    },
}

impl fmt::Debug for Command {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Intent(id, intent) => formatter
                .debug_tuple("Intent")
                .field(id)
                .field(intent)
                .finish(),
            Self::SnapshotAfterCommands { .. } => formatter
                .debug_struct("SnapshotAfterCommands")
                .finish_non_exhaustive(),
            Self::AddMaster { record, ticket, .. } => formatter
                .debug_struct("AddMaster")
                .field("record", record)
                .field("ticket", ticket)
                .finish_non_exhaustive(),
            Self::RemoveMaster { master, .. } => formatter
                .debug_struct("RemoveMaster")
                .field("master", master)
                .finish_non_exhaustive(),
            Self::Shutdown { deadline, .. } => formatter
                .debug_struct("Shutdown")
                .field("deadline", deadline)
                .finish_non_exhaustive(),
        }
    }
}

/// Allocates intent ids for UIs and the runtime alike, so they never collide.
#[derive(Debug, Default)]
pub(crate) struct IntentIds(AtomicU64);

impl IntentIds {
    pub(crate) fn next(&self) -> IntentId {
        IntentId::new(self.0.fetch_add(1, Ordering::Relaxed).saturating_add(1))
    }
}

/// A cloneable, thread-safe handle to a running [`crate::ClientRuntime`].
///
/// Every method returns without waiting on the network. After shutdown,
/// requests fail with [`ErrorKind::ShuttingDown`] and event streams end.
#[derive(Clone)]
pub struct ClientHandle {
    commands: mpsc::Sender<Command>,
    events: broadcast::WeakSender<RuntimeEvent>,
    snapshots: watch::Receiver<Arc<ClientSnapshot>>,
    intents: Arc<IntentIds>,
}

impl fmt::Debug for ClientHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientHandle")
            .field("closed", &self.commands.is_closed())
            .field("snapshot_version", &self.snapshots.borrow().version())
            .finish_non_exhaustive()
    }
}

impl ClientHandle {
    pub(crate) fn new(
        commands: mpsc::Sender<Command>,
        events: broadcast::WeakSender<RuntimeEvent>,
        snapshots: watch::Receiver<Arc<ClientSnapshot>>,
        intents: Arc<IntentIds>,
    ) -> Self {
        Self {
            commands,
            events,
            snapshots,
            intents,
        }
    }

    /// Queues `intent` for the client core and returns the id its
    /// [`client_state::view::ClientEvent::Intent`] events carry.
    ///
    /// Durable changes go through the outbox and survive reconnects; nothing
    /// cancels them once queued.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Busy`] when the command queue is full and
    /// [`ErrorKind::ShuttingDown`] after shutdown; the intent was not queued.
    pub fn intent(&self, intent: Intent) -> Result<IntentId, Error> {
        let id = self.intents.next();
        match self.commands.try_send(Command::Intent(id, intent)) {
            Ok(()) => Ok(id),
            Err(mpsc::error::TrySendError::Full(_)) => Err(client_runtime_err!(
                Busy,
                "too many commands are waiting for the client core"
            )),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(Error::shutting_down()),
        }
    }

    /// A new event subscription, starting with the next event. Each stream
    /// is bounded on its own; see [`EventStream`].
    pub fn events(&self) -> EventStream {
        self.events
            .upgrade()
            .map_or_else(EventStream::closed, |sender| {
                EventStream::new(sender.subscribe())
            })
    }

    /// The latest published state. Never blocks the state owner.
    pub fn snapshot(&self) -> Arc<ClientSnapshot> {
        Arc::clone(&self.snapshots.borrow())
    }

    /// Returns a snapshot after every command accepted before this request on the
    /// runtime command queue has been applied.
    ///
    /// The caller owns one absolute deadline for enqueue and reply. The owner
    /// does no I/O for this request, and the snapshot is the last published
    /// projection after earlier queued commands.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Timeout`] if the deadline expires while enqueueing or
    /// waiting for the owner, and [`ErrorKind::ShuttingDown`] if the owner has
    /// stopped. No client state is changed by the request.
    ///
    /// # Cancellation
    ///
    /// Cancellation before enqueue has no effect. After enqueue, the read-only
    /// request may still complete; it creates no task, performs no I/O, and
    /// does not affect command ordering or cleanup.
    pub async fn snapshot_after_commands(
        &self,
        deadline: Instant,
    ) -> Result<Arc<ClientSnapshot>, Error> {
        if deadline <= Instant::now() {
            return Err(client_runtime_err!(
                Timeout,
                "client snapshot deadline expired"
            ));
        }
        let (reply, answer) = oneshot::channel();
        let command = Command::SnapshotAfterCommands { reply };
        let until = tokio::time::Instant::from_std(deadline);
        tokio::time::timeout_at(until, async {
            self.commands
                .send(command)
                .await
                .map_err(|_closed| Error::shutting_down())?;
            answer.await.map_err(|_dropped| Error::shutting_down())
        })
        .await
        .map_err(|_elapsed| client_runtime_err!(Timeout, "client snapshot deadline expired"))?
    }

    /// Waits until a snapshot newer than the last one this handle saw is published.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::ShuttingDown`] once the runtime has stopped.
    ///
    /// # Cancellation
    ///
    /// Cancel-safe; no deadline, so select against the caller's own.
    pub async fn changed(&mut self) -> Result<Arc<ClientSnapshot>, Error> {
        self.snapshots
            .changed()
            .await
            .map_err(|_closed| Error::shutting_down())?;
        Ok(Arc::clone(&self.snapshots.borrow_and_update()))
    }

    /// Registers the master an invite names and pairs with it (S3-1 §3.3).
    ///
    /// A fresh device keypair is generated for this master; it is stored in
    /// the key store, with the registry entry, only once the master answers
    /// `Paired` ([`RuntimeEvent::CredentialSaved`]).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Entropy`] when no keypair can be generated,
    /// [`ErrorKind::LocalStore`] when the wall clock is unreadable,
    /// [`ErrorKind::Busy`] at the master limit and [`ErrorKind::ShuttingDown`].
    /// Nothing is registered on error.
    ///
    /// A master that is already known is re-paired: its live connection state
    /// is replaced, and its stored endpoints, label and credential are
    /// overwritten once the master answers `Paired`. Its cache is kept; a
    /// failed pairing leaves the stored entry unchanged.
    ///
    /// # Cancellation
    ///
    /// Waits only for the state owner. Dropping the future after the command
    /// was queued still registers the master.
    pub async fn add_master(&self, invite: Invite) -> Result<MasterId, Error> {
        let device = crypto::generate_noise_keypair().map_err(|error| {
            client_runtime_err!(Entropy, "device keypair could not be generated", error)
        })?;
        let id = invite.master_key.master_id();
        let added_at = time_base::Timestamp::now()
            .map_err(|error| Error::local_store("wall clock is unreadable", error))?;
        let record = client_state::RegistryRecord {
            master_key: *invite.master_key.as_bytes(),
            label: invite.label,
            endpoints: invite.endpoints,
            credential_alias: KeyStoreCredentials::alias(id).as_str().to_owned(),
            device_id: id_base::DeviceId::from_static_pub(device.public_key().as_bytes()),
            auto_connect: true,
            state: client_state::MasterState::Active,
            added_at,
            last_ready_at: None,
        };
        let (reply, answer) = oneshot::channel();
        self.request(Command::AddMaster {
            record: Box::new(record),
            device,
            ticket: invite.ticket,
            reply,
        })
        .await?;
        answer.await.map_err(|_dropped| Error::shutting_down())?
    }

    /// Disconnects and forgets a master: its credential, registry entry, cached
    /// data and stored outbox entries.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::UnknownMaster`] and [`ErrorKind::ShuttingDown`]. Local
    /// store failures are reported as [`RuntimeEvent::LocalStoreFailed`].
    ///
    /// # Cancellation
    ///
    /// As [`Self::add_master`].
    pub async fn remove_master(&self, master: MasterId) -> Result<(), Error> {
        let (reply, answer) = oneshot::channel();
        self.request(Command::RemoveMaster { master, reply })
            .await?;
        answer.await.map_err(|_dropped| Error::shutting_down())?
    }

    async fn request(&self, command: Command) -> Result<(), Error> {
        self.commands
            .send(command)
            .await
            .map_err(|_closed| Error::shutting_down())
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ClientHandle>();
};
