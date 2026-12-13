//! The state owner: the single holder of [`ClientState`]. It turns commands,
//! connection events and wakes into inputs and performs the resulting effects.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::pending;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Instant;

use client_state::view::{Intent, IntentId, MasterSpec, Q};
use client_state::{
    CachedMaster, ClaimedIntent, ClientState, ConnectionId, Input, MasterState,
    OUTBOX_HEARTBEAT_INTERVAL, RegistryRecord, StoredIntent,
};
use crypto::NoiseKeyPair;
use id_base::{IdempotencyKey, MasterId, SessionId};
use protocol::WireCodec;
use runtime_base::{BlockingPool, CancellationToken, TaskOwner};
use tokio::sync::{broadcast, mpsc, watch};

use crate::config::{AttentionFeed, RuntimeConfig};
use crate::connection::{ConnEvent, Outbound};
use crate::events::{LocalStoreOperation, RuntimeEvent};
use crate::handle::{Command, IntentIds};
use crate::snapshot::ClientSnapshot;
use crate::snapshot::OutboxWriteState;
use crate::worker::{StoreJob, StoreWorker};

mod commands;
mod effects;
mod outbox_receipts;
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
    StoreFailed {
        master: Option<MasterId>,
        operation: LocalStoreOperation,
        message: String,
    },
    PairingSaved {
        master: MasterId,
    },
    Claimed {
        master: MasterId,
        intents: Vec<StoredIntent>,
    },
    OutboxPut {
        tag: OutboxReceiptTag,
        result: OutboxPutResult,
    },
}

#[derive(Debug)]
pub(crate) enum OutboxPutResult {
    Stored,
    Unavailable,
    Failed {
        operation: LocalStoreOperation,
        message: String,
    },
}

#[derive(Clone, Copy)]
pub(crate) struct OutboxReceiptTag {
    pub(crate) intent: IntentId,
    pub(crate) master: MasterId,
    pub(crate) key: IdempotencyKey,
    pub(crate) generation: u64,
}

impl std::fmt::Debug for OutboxReceiptTag {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OutboxReceiptTag")
            .field("intent", &self.intent)
            .field("master", &self.master)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
struct OutboxReceipt {
    master: MasterId,
    key: IdempotencyKey,
    generation: u64,
    state: OutboxWriteState,
}

/// One registered master and the device key it connects with.
#[derive(Debug)]
struct Slot {
    record: RegistryRecord,
    device: NoiseKeyPair,
}

/// What [`Owner::load`] seeds a stored master with.
#[derive(Debug, Default)]
pub(crate) struct Loaded {
    pub(crate) cached: Option<CachedMaster>,
    pub(crate) claimed: Vec<StoredIntent>,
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
    pub(crate) pool: BlockingPool,
    pub(crate) intents: Arc<IntentIds>,
    /// Whether a durable outbox store is configured; arms the heartbeat.
    pub(crate) durable: bool,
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
    pool: BlockingPool,
    intents: Arc<IntentIds>,
    store: Option<mpsc::Sender<StoreJob>>,
    heartbeat: Option<Instant>,
    outbox_receipts: BTreeMap<IntentId, OutboxReceipt>,
    store_generation: u64,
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
            pool: parts.pool,
            intents: parts.intents,
            store: None,
            heartbeat: parts
                .durable
                .then(|| Instant::now() + OUTBOX_HEARTBEAT_INTERVAL),
            outbox_receipts: BTreeMap::new(),
            store_generation: 0,
        }
    }

    /// Starts the store worker; every store write goes through it in order.
    pub(crate) fn start_store(&mut self, worker: StoreWorker) -> Result<(), Error> {
        let (jobs, receiver) = mpsc::channel(self.config.store_queue);
        self.tasks
            .spawn("client-store", move |token| worker.run(receiver, token))
            .map_err(|error| Error::runtime("store worker could not start", error))?;
        self.store = Some(jobs);
        Ok(())
    }

    /// The channel store jobs report on.
    pub(crate) fn reports(&self) -> mpsc::Sender<Internal> {
        self.input_sender.clone()
    }

    /// Queues store work; a full queue drops it and says so.
    pub(super) fn enqueue(&mut self, job: StoreJob) {
        let Some(store) = &self.store else {
            return;
        };
        match store.try_send(job) {
            Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.emit(RuntimeEvent::LocalStoreFailed {
                    master: None,
                    operation: LocalStoreOperation::QueueFull,
                    message: String::from("store queue is full"),
                });
            }
        }
    }

    /// Registers a stored master before the loop starts, with its cached data
    /// and the outbox entries this runtime claimed.
    pub(crate) fn load(&mut self, record: RegistryRecord, device: NoiseKeyPair, loaded: Loaded) {
        let id = record.master_id();
        let spec = MasterSpec {
            id,
            label: record.label.clone(),
            endpoints: record.endpoints.clone(),
            // Connects once the cache has seeded the projections.
            auto_connect: false,
            ticket: None,
            state: record.state,
        };
        let auto_connect = record.auto_connect && record.state == MasterState::Active;
        self.slots.insert(id, Slot { record, device });
        self.apply(Input::AddMaster(spec));
        if let Some(cached) = loaded.cached {
            self.apply(Input::CacheLoaded {
                master: id,
                cached: Box::new(cached),
            });
        }
        self.claimed(id, loaded.claimed);
        self.follow_attention(id);
        if auto_connect {
            let intent = self.intents.next();
            self.apply(Input::Intent(intent, Intent::Connect(id)));
        }
    }

    fn claimed(&mut self, master: MasterId, intents: Vec<StoredIntent>) {
        if intents.is_empty() {
            return;
        }
        let intents = intents
            .into_iter()
            .map(|stored| {
                let intent = self.intents.next();
                self.mark_claimed(intent, master, stored.idempotency_key);
                ClaimedIntent { intent, stored }
            })
            .collect();
        self.apply(Input::IntentsClaimed { master, intents });
    }

    fn on_heartbeat(&mut self) {
        self.heartbeat = Some(Instant::now() + OUTBOX_HEARTBEAT_INTERVAL);
        let masters = self
            .slots
            .iter()
            .filter(|(_, slot)| slot.record.state == MasterState::Active)
            .map(|(id, _)| *id)
            .collect();
        self.enqueue(StoreJob::Heartbeat { masters });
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
            let heartbeat = self.heartbeat;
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
                () = sleep_until(heartbeat) => self.on_heartbeat(),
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
            Internal::PairingSaved { master } => {
                self.emit(RuntimeEvent::CredentialSaved { master });
            }
            Internal::StoreFailed {
                master,
                operation,
                message,
            } => self.emit(RuntimeEvent::LocalStoreFailed {
                master,
                operation,
                message,
            }),
            Internal::Claimed { master, intents } => {
                if self.slots.contains_key(&master) {
                    self.claimed(master, intents);
                }
            }
            Internal::OutboxPut { tag, result } => self.outbox_put(tag, result),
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
        let records: BTreeMap<MasterId, RegistryRecord> = self
            .slots
            .iter()
            .map(|(id, slot)| (*id, slot.record.clone()))
            .collect();
        let (outboxes, outbox_writes) = self.outbox_snapshot_data();
        let snapshot = ClientSnapshot::capture(
            self.version,
            &self.state,
            (&self.sessions, &self.queues),
            &records,
            outboxes,
            outbox_writes,
        );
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
