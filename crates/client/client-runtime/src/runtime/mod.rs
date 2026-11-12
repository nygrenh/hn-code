//! [`ClientRuntime`]: starts the state owner and owns it until shutdown.
use crate::prelude::*;

use std::fmt;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Instant;

use client_state::{ClientState, OsEntropy};
use crypto::NoiseKeyPair;
use key_store::KeyStore;
use runtime_base::{BlockingPool, BlockingPoolLimits, TaskOwner};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::config::RuntimeConfig;
use crate::credentials::KeyStoreCredentials;
use crate::events::EventStream;
use crate::handle::{ClientHandle, Command, IntentIds};
use crate::owner::{Owner, OwnerParts};
use crate::registry::{MasterEntry, RegistryStore};
use crate::snapshot::ClientSnapshot;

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
    /// Loads the registry and device credentials, then starts the state owner,
    /// which connects every `auto_connect` master.
    ///
    /// Returns the runtime and an event stream subscribed before the first
    /// event, so no startup event is missed.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] for a zero capacity in `config`,
    /// [`ErrorKind::LocalStore`] when the registry or a credential cannot be
    /// read, [`ErrorKind::Entropy`] when no device keypair can be generated
    /// for a master without a credential, and [`ErrorKind::Runtime`] outside a
    /// Tokio runtime. Nothing keeps running on error.
    ///
    /// # Blocking and cancellation
    ///
    /// Store reads run on a blocking pool, each bounded by
    /// [`RuntimeConfig::io_timeout`] for its start. Dropping the future before
    /// it returns leaves no task behind.
    pub async fn start(
        config: RuntimeConfig,
        key_store: Arc<dyn KeyStore>,
        registry: Arc<dyn RegistryStore>,
    ) -> Result<(Self, EventStream), Error> {
        config.validate()?;
        let pool = BlockingPool::new(BlockingPoolLimits::default());
        let credentials = Arc::new(KeyStoreCredentials::new(key_store));
        let masters = load(&pool, &config, &credentials, &registry).await?;

        let (commands, command_receiver) = mpsc::channel(config.command_capacity);
        let (events, first_stream) = broadcast::channel(config.event_capacity);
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
        let mut owner = Owner::new(
            OwnerParts {
                config,
                state,
                commands: command_receiver,
                events,
                snapshots,
                credentials,
                registry,
                pool,
                intents,
            },
            tasks.token(),
        );
        for (entry, device) in masters {
            owner.load(entry, device);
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

/// Reads registry entries and their credentials. A master without a stored
/// credential gets a fresh, unstored keypair and pairs again.
async fn load(
    pool: &BlockingPool,
    config: &RuntimeConfig,
    credentials: &Arc<KeyStoreCredentials>,
    registry: &Arc<dyn RegistryStore>,
) -> Result<Vec<(MasterEntry, NoiseKeyPair)>, Error> {
    let registry = Arc::clone(registry);
    let entries = pool
        .run_by(
            Instant::now() + config.io_timeout,
            "load-registry",
            move || registry.load(),
        )
        .await
        .map_err(|error| Error::runtime("registry could not be loaded", error))??;
    if entries.len() > config.max_masters {
        return Err(client_runtime_err!(
            Invalid {
                field: "max_masters"
            },
            "registry holds more masters than allowed"
        ));
    }
    let mut masters = Vec::with_capacity(entries.len());
    for entry in entries {
        let id = entry.id();
        let credentials = Arc::clone(credentials);
        let stored = pool
            .run_by(
                Instant::now() + config.io_timeout,
                "load-credential",
                move || credentials.load(id),
            )
            .await
            .map_err(|error| Error::runtime("credential could not be loaded", error))??;
        let device = match stored {
            Some(credential) if credential.master_static_key() == entry.key().as_bytes() => {
                credential.device_keypair().clone()
            }
            _ => crypto::generate_noise_keypair().map_err(|error| {
                client_runtime_err!(Entropy, "device keypair could not be generated", error)
            })?,
        };
        masters.push((entry, device));
    }
    Ok(masters)
}
