//! [`ClientRuntime`]: starts the state owner and owns it until shutdown.
use crate::prelude::*;

use std::fmt;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Instant;

use client_state::{
    CacheMode, CachedMaster, ClientCache, ClientRegistry, ClientState, MasterState, OsEntropy,
    OutboxDurability, OutboxStore, OwnerInstance, RegistryRecord, StoredIntent,
};
use crypto::NoiseKeyPair;
use id_base::{IdempotencyKey, MasterId};
use key_store::KeyStore;
use runtime_base::{BlockingPool, BlockingPoolLimits, TaskOwner};
use time_base::Timestamp;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::config::RuntimeConfig;
use crate::credentials::KeyStoreCredentials;
use crate::events::{EventStream, LocalStoreOperation, RuntimeEvent};
use crate::handle::{ClientHandle, Command, IntentIds};
use crate::owner::{Loaded, Owner, OwnerParts};
use crate::snapshot::ClientSnapshot;
use crate::stores::{MemoryRegistry, RuntimeStores};
use crate::worker::StoreWorker;

/// The supervised client runtime. Owns the state-owner task, which owns every
/// connection and store task. Dropping it aborts them all; call
/// [`Self::shutdown`] to say goodbye to masters and join everything.
pub struct ClientRuntime {
    tasks: TaskOwner,
    handle: ClientHandle,
    commands: mpsc::Sender<Command>,
}

impl fmt::Debug for ClientRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientRuntime")
            .field("tasks", &self.tasks)
            .field("handle", &self.handle)
            .finish()
    }
}

impl ClientRuntime {
    /// Loads the registry, device credentials, cached data and this runtime's
    /// outbox entries, then starts the state owner, which connects every
    /// `auto_connect` master and leaves the others for [`Intent::Connect`].
    ///
    /// Absent stores fall back as [`RuntimeStores`] documents. A fresh owner
    /// instance claims the stored outbox entries whose owner went silent for
    /// [`client_state::OUTBOX_OWNER_STALE_AFTER`]; its heartbeat keeps its own.
    ///
    /// Returns the runtime and an event stream subscribed before the first
    /// event, so no startup event is missed.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] for a zero capacity in `config` or more stored
    /// masters than `max_masters`, [`ErrorKind::LocalStore`] when the registry
    /// or a credential cannot be read, [`ErrorKind::Entropy`] when no owner
    /// instance or device keypair can be generated, and [`ErrorKind::Runtime`]
    /// outside a Tokio runtime. A failed cache load or claim is not an error: it
    /// is reported as [`RuntimeEvent::LocalStoreFailed`] and the master starts
    /// without it. Nothing keeps running on error.
    ///
    /// # Blocking and cancellation
    ///
    /// Store reads run on a blocking pool, each bounded by
    /// [`RuntimeConfig::io_timeout`] for its start. Dropping the future before
    /// it returns leaves no task behind.
    ///
    /// [`Intent::Connect`]: client_state::view::Intent::Connect
    pub async fn start(
        mut config: RuntimeConfig,
        key_store: Arc<dyn KeyStore>,
        stores: RuntimeStores,
    ) -> Result<(Self, EventStream), Error> {
        config.validate()?;
        let RuntimeStores {
            registry,
            outbox,
            mut cache,
        } = stores;
        let registry = registry.unwrap_or_else(|| Arc::new(MemoryRegistry::new()));
        config.client.outbox = if outbox.is_some() {
            OutboxDurability::Durable
        } else {
            OutboxDurability::Volatile
        };
        config.client.cache = if cache.is_some() {
            CacheMode::On
        } else {
            CacheMode::Off
        };
        let owner_instance = IdempotencyKey::random()
            .map(|key| OwnerInstance::from_bytes(key.into_bytes()))
            .map_err(|error| {
                client_runtime_err!(Entropy, "owner instance could not be generated", error)
            })?;
        let pool = BlockingPool::new(BlockingPoolLimits::default());
        let credentials = Arc::new(KeyStoreCredentials::new(key_store));
        let (events, first_stream) = broadcast::channel(config.event_capacity);
        let mut loader = Loader {
            pool: &pool,
            config: &config,
            events: &events,
            owner: owner_instance,
        };
        let masters = loader.masters(&credentials, &registry).await?;
        let mut loaded = Vec::with_capacity(masters.len());
        for (record, device) in masters {
            let seed = if record.state == MasterState::Active {
                let id = record.master_id();
                Loaded {
                    cached: loader.cache(&mut cache, id).await,
                    claimed: loader.claim(outbox.as_ref(), id).await,
                }
            } else {
                Loaded::default()
            };
            loaded.push((record, device, seed));
        }

        let (commands, command_receiver) = mpsc::channel(config.command_capacity);
        let (snapshots, snapshot_receiver) = watch::channel(Arc::new(ClientSnapshot::default()));
        let intents = Arc::new(IntentIds::default());
        let handle = ClientHandle::new(
            commands.clone(),
            events.downgrade(),
            snapshot_receiver,
            Arc::clone(&intents),
        );
        let mut tasks = TaskOwner::new("client-runtime", NonZeroUsize::MIN);
        let state = ClientState::new(config.client.clone(), Box::new(OsEntropy));
        let durable = outbox.is_some();
        let mut owner = Owner::new(
            OwnerParts {
                config,
                state,
                commands: command_receiver,
                events,
                snapshots,
                pool: pool.clone(),
                intents,
                durable,
            },
            tasks.token(),
        );
        let worker = StoreWorker {
            registry,
            outbox,
            cache,
            credentials,
            pool,
            owner: owner_instance,
            reports: owner.reports(),
        };
        owner.start_store(worker)?;
        for (record, device, seed) in loaded {
            owner.load(record, device, seed);
        }
        tasks
            .spawn("client-state-owner", move |token| owner.run(token))
            .map_err(|error| Error::runtime("state owner could not start", error))?;
        let runtime = Self {
            tasks,
            handle,
            commands,
        };
        Ok((runtime, EventStream::new(first_stream)))
    }

    /// A handle for UIs; clone it freely.
    pub fn handle(&self) -> ClientHandle {
        self.handle.clone()
    }

    /// Stops the runtime: every connected master gets `Goodbye`, writers flush
    /// and close, store writes finish, and every task is joined.
    ///
    /// Tasks still running at `deadline` are aborted and joined. Afterwards
    /// handle requests fail with [`ErrorKind::ShuttingDown`] and event streams
    /// end. Unconfirmed changes in the in-memory outbox are lost (P6 persists them).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::ShutdownUnclean`] when a task failed or had to be aborted.
    /// The runtime holds no task either way.
    ///
    /// # Cancellation
    ///
    /// Dropping the future drops the runtime, which aborts the remaining tasks.
    pub async fn shutdown(mut self, deadline: Instant) -> Result<(), Error> {
        let (reply, answer) = oneshot::channel();
        let until = tokio::time::Instant::from_std(deadline);
        let asked = tokio::time::timeout_at(
            until,
            self.commands.send(Command::Shutdown { deadline, reply }),
        )
        .await;
        let drained = match asked {
            Ok(Ok(())) => matches!(tokio::time::timeout_at(until, answer).await, Ok(Ok(Ok(())))),
            _ => false,
        };
        let report = self.tasks.shutdown(deadline).await;
        if drained && report.is_clean() {
            Ok(())
        } else {
            Err(client_runtime_err!(
                ShutdownUnclean,
                "client runtime did not stop cleanly"
            ))
        }
    }
}

/// Startup reads, each on the blocking pool with a start deadline.
struct Loader<'a> {
    pool: &'a BlockingPool,
    config: &'a RuntimeConfig,
    events: &'a broadcast::Sender<RuntimeEvent>,
    owner: OwnerInstance,
}

impl Loader<'_> {
    fn deadline(&self) -> Instant {
        Instant::now() + self.config.io_timeout
    }

    fn failed(&self, master: MasterId, operation: LocalStoreOperation, message: String) {
        // The first stream is already subscribed, so this is not lost.
        let _ignored = self.events.send(RuntimeEvent::LocalStoreFailed {
            master: Some(master),
            operation,
            message,
        });
    }

    /// Registry entries and their credentials. A master without a stored
    /// credential gets a fresh, unstored keypair and pairs again.
    async fn masters(
        &mut self,
        credentials: &Arc<KeyStoreCredentials>,
        registry: &Arc<dyn ClientRegistry>,
    ) -> Result<Vec<(RegistryRecord, NoiseKeyPair)>, Error> {
        let reader = Arc::clone(registry);
        let records = self
            .pool
            .run_by(self.deadline(), "load-registry", move || reader.masters())
            .await
            .map_err(|error| Error::runtime("registry could not be loaded", error))?
            .map_err(|error| Error::local_store("registry could not be read", error))?;
        if records.len() > self.config.max_masters {
            return Err(client_runtime_err!(
                Invalid {
                    field: "max_masters"
                },
                "registry holds more masters than allowed"
            ));
        }
        let mut masters = Vec::with_capacity(records.len());
        for record in records {
            let id = record.master_id();
            let credentials = Arc::clone(credentials);
            let stored = self
                .pool
                .run_by(self.deadline(), "load-credential", move || {
                    credentials.load(id)
                })
                .await
                .map_err(|error| Error::runtime("credential could not be loaded", error))??;
            let device = match stored {
                Some(credential) if credential.master_static_key() == &record.master_key => {
                    credential.device_keypair().clone()
                }
                _ => crypto::generate_noise_keypair().map_err(|error| {
                    client_runtime_err!(Entropy, "device keypair could not be generated", error)
                })?,
            };
            masters.push((record, device));
        }
        Ok(masters)
    }

    /// What the cache holds for `master`; a failure is reported and the cache
    /// stays in place for writes.
    async fn cache(
        &mut self,
        cache: &mut Option<Box<dyn ClientCache>>,
        master: MasterId,
    ) -> Option<CachedMaster> {
        let mut taken = cache.take()?;
        let result = self
            .pool
            .run_by(self.deadline(), "load-cache", move || {
                let loaded = taken.load(master);
                (taken, loaded)
            })
            .await;
        match result {
            Ok((back, loaded)) => {
                *cache = Some(back);
                match loaded {
                    Ok(loaded) => Some(loaded),
                    Err(error) => {
                        self.failed(master, LocalStoreOperation::Load, error.to_string());
                        None
                    }
                }
            }
            Err(error) => {
                self.failed(master, LocalStoreOperation::Load, error.to_string());
                None
            }
        }
    }

    /// Claims `master`'s outbox entries for this owner instance.
    async fn claim(
        &mut self,
        outbox: Option<&Arc<dyn OutboxStore>>,
        master: MasterId,
    ) -> Vec<StoredIntent> {
        let Some(outbox) = outbox.map(Arc::clone) else {
            return Vec::new();
        };
        let owner = self.owner;
        let result = self
            .pool
            .run_by(self.deadline(), "claim-outbox", move || {
                let now =
                    Timestamp::now().map_err(|error| client_state::Error::port("clock", error))?;
                outbox.claim_intents(owner, master, now)
            })
            .await;
        match result {
            Ok(Ok(intents)) => intents,
            Ok(Err(error)) => {
                self.failed(master, LocalStoreOperation::Claim, error.to_string());
                Vec::new()
            }
            Err(error) => {
                self.failed(master, LocalStoreOperation::Claim, error.to_string());
                Vec::new()
            }
        }
    }
}
