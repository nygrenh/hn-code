//! The state owner: the single holder of [`ClientState`]. It turns commands,
//! connection events and wakes into inputs and performs the resulting effects.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::pending;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Instant;

use client_state::view::{Intent, MasterSpec, Q};
use client_state::{ClientState, ConnectionId, Input};
use crypto::NoiseKeyPair;
use id_base::{MasterId, SessionId};
use protocol::WireCodec;
use runtime_base::{BlockingPool, CancellationToken, TaskOwner};
use tokio::sync::{broadcast, mpsc, watch};

use crate::config::{AttentionFeed, RuntimeConfig};
use crate::connection::{ConnEvent, Outbound};
use crate::credentials::KeyStoreCredentials;
use crate::events::{LocalStoreOperation, RuntimeEvent};
use crate::handle::{Command, IntentIds};
use crate::registry::{MasterEntry, RegistryStore};
use crate::snapshot::ClientSnapshot;

mod commands;
mod effects;
mod persist;
mod shutdown;

/// What tasks the owner spawned report back.
#[derive(Debug)]
pub(crate) enum Internal {
    Conn {
        master: MasterId,
        conn: ConnectionId,
        event: ConnEvent,
    },
    Stored {
        master: MasterId,
        failure: Option<(LocalStoreOperation, String)>,
    },
}

/// One registered master and the device key it connects with.
#[derive(Debug)]
struct Slot {
    entry: MasterEntry,
    device: NoiseKeyPair,
}

/// The current connection of a master.
#[derive(Debug)]
struct Live {
    conn: ConnectionId,
    frames: mpsc::Sender<Outbound>,
    codec: Option<(WireCodec, usize)>,
}

/// A connection task's terminal failure, delivered outside the bounded input queue.
#[derive(Debug)]
pub(crate) struct ConnectionFailure {
    pub(crate) master: MasterId,
    pub(crate) conn: ConnectionId,
}

/// Channels and stores the owner works with.
pub(crate) struct OwnerParts {
    pub(crate) config: RuntimeConfig,
    pub(crate) state: ClientState,
    pub(crate) commands: mpsc::Receiver<Command>,
    pub(crate) events: broadcast::Sender<RuntimeEvent>,
    pub(crate) snapshots: watch::Sender<Arc<ClientSnapshot>>,
    pub(crate) credentials: Arc<KeyStoreCredentials>,
    pub(crate) registry: Arc<dyn RegistryStore>,
    pub(crate) pool: BlockingPool,
    pub(crate) intents: Arc<IntentIds>,
}

pub(crate) struct Owner {
    config: RuntimeConfig,
    state: ClientState,
    slots: BTreeMap<MasterId, Slot>,
    live: BTreeMap<MasterId, Live>,
    sessions: BTreeSet<Q<SessionId>>,
    queues: BTreeSet<Q<SessionId>>,
    wake: Option<Instant>,
    tasks: TaskOwner,
    input_sender: mpsc::Sender<Internal>,
    inputs: mpsc::Receiver<Internal>,
    failure_sender: mpsc::UnboundedSender<ConnectionFailure>,
    failures: mpsc::UnboundedReceiver<ConnectionFailure>,
    commands: mpsc::Receiver<Command>,
    events: broadcast::Sender<RuntimeEvent>,
    snapshots: watch::Sender<Arc<ClientSnapshot>>,
    version: u64,
    credentials: Arc<KeyStoreCredentials>,
    registry: Arc<dyn RegistryStore>,
    pool: BlockingPool,
    intents: Arc<IntentIds>,
}

impl Owner {
    pub(crate) fn new(parts: OwnerParts, parent: &CancellationToken) -> Self {
        let (input_sender, inputs) = mpsc::channel(parts.config.input_capacity);
        let (failure_sender, failures) = mpsc::unbounded_channel();
        // One connection plus one store job per master, with room for stragglers.
        let capacity = parts
            .config
            .max_masters
            .saturating_mul(2)
            .saturating_add(16);
        let capacity = NonZeroUsize::new(capacity).unwrap_or(NonZeroUsize::MIN);
        Self {
            tasks: TaskOwner::with_parent("client-connections", capacity, parent),
            config: parts.config,
            state: parts.state,
            slots: BTreeMap::new(),
            live: BTreeMap::new(),
            sessions: BTreeSet::new(),
            queues: BTreeSet::new(),
            wake: None,
            input_sender,
            inputs,
            failure_sender,
            failures,
            commands: parts.commands,
            events: parts.events,
            snapshots: parts.snapshots,
            version: 0,
            credentials: parts.credentials,
            registry: parts.registry,
            pool: parts.pool,
            intents: parts.intents,
        }
    }

    /// Registers a stored master before the loop starts.
    pub(crate) fn load(&mut self, entry: MasterEntry, device: NoiseKeyPair) {
        let spec = MasterSpec {
            id: entry.id(),
            label: entry.label().to_owned(),
            endpoints: entry.endpoints().to_vec(),
            auto_connect: entry.auto_connect(),
            ticket: None,
        };
        let id = entry.id();
        self.slots.insert(id, Slot { entry, device });
        self.apply(Input::AddMaster(spec));
        self.follow_attention(id);
    }

    /// Follows the master's attention feed when configured; client-state
    /// resubscribes it from its cursor after every reconnect.
    fn follow_attention(&mut self, master: MasterId) {
        if self.config.attention == AttentionFeed::Follow {
            let id = self.intents.next();
            self.apply(Input::Intent(id, Intent::SubscribeAttention(master)));
        }
    }

    /// Runs until shutdown. Returns the drain outcome.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::ShutdownUnclean`] when a task failed or had to be aborted.
    pub(crate) async fn run(mut self, token: CancellationToken) -> Result<(), Error> {
        loop {
            let wake = self.wake;
            tokio::select! {
                () = token.cancelled() => {
                    // Dropped without `shutdown`: stop at once.
                    return self.finish(Instant::now()).await;
                }
                command = self.commands.recv() => match command {
                    Some(Command::Shutdown { deadline, reply }) => {
                        let outcome = self.finish(deadline).await;
                        // The caller may have stopped waiting; the task result reports it too.
                        let echo = outcome.as_ref().map_err(|_unclean| {
                            client_runtime_err!(
                                ShutdownUnclean,
                                "client runtime did not stop cleanly"
                            )
                        });
                        let _ignored = reply.send(echo.copied());
                        return outcome;
                    }
                    Some(command) => self.on_command(command),
                    None => return self.finish(Instant::now()).await,
                },
                Some(input) = self.inputs.recv() => self.on_internal(input),
                Some(failure) = self.failures.recv() => self.on_connection(
                    failure.master,
                    failure.conn,
                    ConnEvent::Transport(client_state::TransportEvent::Failed),
                ),
                () = sleep_until(wake) => {
                    self.wake = None;
                    self.apply(Input::Tick);
                }
                Some(joined) = self.tasks.join_next(), if !self.tasks.is_empty() => {
                    if let Err(error) = joined {
                        self.emit(RuntimeEvent::TaskFailed { task: task_name(&error) });
                    }
                }
            }
        }
    }

    fn on_internal(&mut self, input: Internal) {
        match input {
            Internal::Conn {
                master,
                conn,
                event,
            } => self.on_connection(master, conn, event),
            Internal::Stored { master, failure } => match failure {
                None => self.emit(RuntimeEvent::CredentialSaved { master }),
                Some((operation, message)) => self.emit(RuntimeEvent::LocalStoreFailed {
                    master,
                    operation,
                    message,
                }),
            },
        }
    }

    /// Feeds inputs, performing each batch of effects before the next input.
    fn apply(&mut self, input: Input) {
        let mut queue = VecDeque::from([input]);
        while let Some(input) = queue.pop_front() {
            let effects = self.state.handle(Instant::now(), input);
            for effect in effects {
                self.perform(effect, &mut queue);
            }
        }
        self.publish();
    }

    fn publish(&mut self) {
        self.version = self.version.saturating_add(1);
        let snapshot =
            ClientSnapshot::capture(self.version, &self.state, &self.sessions, &self.queues);
        self.snapshots.send_replace(Arc::new(snapshot));
    }

    fn emit(&self, event: RuntimeEvent) {
        // No subscriber is not an error: state is in the snapshot.
        let _ignored = self.events.send(event);
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => pending().await,
    }
}

fn task_name(error: &runtime_base::Error) -> &'static str {
    match error.kind() {
        runtime_base::ErrorKind::TaskFailed { task }
        | runtime_base::ErrorKind::TaskPanicked { task }
        | runtime_base::ErrorKind::TaskAborted { task } => task,
        _ => "unknown",
    }
}
