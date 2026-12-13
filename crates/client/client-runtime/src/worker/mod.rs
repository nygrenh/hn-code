//! The store worker: one task that performs every device-store write in order,
//! each on the blocking pool, and reports failures and claims to the owner.
use crate::prelude::*;

use std::fmt;
use std::sync::Arc;

use client_state::{
    CacheWrite, ClientCache, ClientRegistry, OutboxStore, OwnerInstance, StoreWrite, StoredIntent,
};
use id_base::MasterId;
use key_store::DeviceCredential;
use runtime_base::{BlockingPool, CancellationToken};
use time_base::Timestamp;
use tokio::sync::mpsc;

use crate::credentials::KeyStoreCredentials;
use crate::events::LocalStoreOperation;
use crate::owner::{Internal, OutboxPutResult, OutboxReceiptTag};

/// One unit of store work.
pub(crate) enum StoreJob {
    Write(StoreWrite),
    PutIntent {
        intent: client_state::view::IntentId,
        generation: u64,
        stored: StoredIntent,
    },
    /// The credential, then the registry entry, of a newly paired master.
    SavePairing {
        master: MasterId,
        credential: DeviceCredential,
        record: client_state::RegistryRecord,
    },
    /// Deletes a removed master's credential and everything stored for it.
    Forget {
        master: MasterId,
    },
    /// Refreshes this owner's heartbeat, then claims each master's entries.
    Heartbeat {
        masters: Vec<MasterId>,
    },
}

impl fmt::Debug for StoreJob {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Write(write) => formatter.debug_tuple("Write").field(write).finish(),
            Self::PutIntent {
                intent,
                generation,
                stored,
            } => formatter
                .debug_struct("PutIntent")
                .field("intent", intent)
                .field("generation", generation)
                .field("master", &stored.master)
                .finish_non_exhaustive(),
            Self::SavePairing { master, .. } => formatter
                .debug_struct("SavePairing")
                .field("master", master)
                .finish_non_exhaustive(),
            Self::Forget { master } => formatter
                .debug_struct("Forget")
                .field("master", master)
                .finish(),
            Self::Heartbeat { masters } => formatter
                .debug_struct("Heartbeat")
                .field("masters", masters)
                .finish(),
        }
    }
}

/// The ports and channels the worker owns.
pub(crate) struct StoreWorker {
    pub(crate) registry: Arc<dyn ClientRegistry>,
    pub(crate) outbox: Option<Arc<dyn OutboxStore>>,
    pub(crate) cache: Option<Box<dyn ClientCache>>,
    pub(crate) credentials: Arc<KeyStoreCredentials>,
    pub(crate) pool: BlockingPool,
    pub(crate) owner: OwnerInstance,
    pub(crate) reports: mpsc::Sender<Internal>,
}

type Failure = (LocalStoreOperation, String);

fn failed(operation: LocalStoreOperation) -> impl Fn(client_state::Error) -> Failure {
    move |error| (operation, error.to_string())
}

fn now(operation: LocalStoreOperation) -> Result<Timestamp, Failure> {
    Timestamp::now().map_err(|error| (operation, error.to_string()))
}

impl StoreWorker {
    /// Runs jobs until the owner drops the sender (after draining) or `token` fires.
    pub(crate) async fn run(
        mut self,
        mut jobs: mpsc::Receiver<StoreJob>,
        token: CancellationToken,
    ) -> Result<(), Error> {
        loop {
            let job = tokio::select! {
                () = token.cancelled() => return Ok(()),
                job = jobs.recv() => job,
            };
            let Some(job) = job else {
                return Ok(());
            };
            self.perform(job).await;
        }
    }

    async fn perform(&mut self, job: StoreJob) {
        match job {
            StoreJob::Write(StoreWrite::Cache(write)) => {
                let master = cache_master(&write);
                let outcome = self.cache_write(write).await;
                self.report(master, outcome).await;
            }
            StoreJob::Write(write) => {
                let master = write_master(&write);
                let outcome = self.write(write).await;
                self.report(master, outcome).await;
            }
            StoreJob::PutIntent {
                intent,
                generation,
                stored,
            } => {
                let master = stored.master;
                let key = stored.idempotency_key;
                let result = match self.outbox.clone() {
                    Some(outbox) => {
                        let owner = self.owner;
                        match self
                            .blocking(
                                "store-outbox-intent",
                                LocalStoreOperation::OutboxWrite,
                                move || put(outbox.as_ref(), owner, &stored),
                            )
                            .await
                        {
                            Ok(()) => OutboxPutResult::Stored,
                            Err((operation, message)) => {
                                OutboxPutResult::Failed { operation, message }
                            }
                        }
                    }
                    None => OutboxPutResult::Unavailable,
                };
                let _ignored = self
                    .reports
                    .send(Internal::OutboxPut {
                        tag: OutboxReceiptTag {
                            intent,
                            master,
                            key,
                            generation,
                        },
                        result,
                    })
                    .await;
            }
            StoreJob::SavePairing {
                master,
                credential,
                record,
            } => {
                let credentials = Arc::clone(&self.credentials);
                let registry = Arc::clone(&self.registry);
                let outcome = self
                    .blocking(
                        "store-pairing",
                        LocalStoreOperation::SaveCredential,
                        move || {
                            credentials.save(master, &credential).map_err(|error| {
                                (LocalStoreOperation::SaveCredential, error.to_string())
                            })?;
                            registry
                                .upsert_master(&record)
                                .map_err(failed(LocalStoreOperation::SaveEntry))
                        },
                    )
                    .await;
                let report = match outcome {
                    Ok(()) => Internal::PairingSaved { master },
                    Err((operation, message)) => Internal::StoreFailed {
                        master: Some(master),
                        operation,
                        message,
                    },
                };
                // The owner may be shutting down; the write itself is done.
                let _ignored = self.reports.send(report).await;
            }
            StoreJob::Forget { master } => {
                let credentials = Arc::clone(&self.credentials);
                let registry = Arc::clone(&self.registry);
                let outcome = self
                    .blocking("forget-master", LocalStoreOperation::Forget, move || {
                        credentials
                            .delete(master)
                            .map_err(|error| (LocalStoreOperation::Forget, error.to_string()))?;
                        registry
                            .remove_master(master)
                            .map_err(failed(LocalStoreOperation::Forget))
                    })
                    .await;
                self.report(Some(master), outcome).await;
            }
            StoreJob::Heartbeat { masters } => self.heartbeat(masters).await,
        }
    }

    async fn heartbeat(&mut self, masters: Vec<MasterId>) {
        let Some(outbox) = self.outbox.clone() else {
            return;
        };
        let owner = self.owner;
        let beat = Arc::clone(&outbox);
        let outcome = self
            .blocking(
                "outbox-heartbeat",
                LocalStoreOperation::Heartbeat,
                move || {
                    let at = now(LocalStoreOperation::Heartbeat)?;
                    beat.heartbeat(owner, at)
                        .map_err(failed(LocalStoreOperation::Heartbeat))
                },
            )
            .await;
        self.report(None, outcome).await;
        for master in masters {
            let claim = Arc::clone(&outbox);
            let claimed = self
                .blocking("outbox-claim", LocalStoreOperation::Claim, move || {
                    let at = now(LocalStoreOperation::Claim)?;
                    claim
                        .claim_intents(owner, master, at)
                        .map_err(failed(LocalStoreOperation::Claim))
                })
                .await;
            match claimed {
                Ok(intents) => {
                    if !intents.is_empty() {
                        let _ignored = self
                            .reports
                            .send(Internal::Claimed { master, intents })
                            .await;
                    }
                }
                Err(failure) => self.report(Some(master), Err(failure)).await,
            }
        }
    }

    async fn write(&mut self, write: StoreWrite) -> Result<(), Failure> {
        let registry = Arc::clone(&self.registry);
        let outbox = self.outbox.clone();
        let owner = self.owner;
        self.blocking(
            "store-write",
            LocalStoreOperation::OutboxWrite,
            move || match write {
                StoreWrite::PutIntent { .. } => Err((
                    LocalStoreOperation::OutboxWrite,
                    String::from("outbox write is missing its receipt identity"),
                )),
                StoreWrite::RemoveIntent { master, key } => match outbox {
                    Some(outbox) => outbox
                        .remove_intent(owner, master, key)
                        .map_err(failed(LocalStoreOperation::OutboxWrite)),
                    None => Ok(()),
                },
                StoreWrite::MasterReady { master } => {
                    let at = now(LocalStoreOperation::RegistryWrite)?;
                    match registry.record_ready(master, at) {
                        // A master not yet stored (pairing failed to save) has no row to touch.
                        Err(error)
                            if matches!(
                                error.kind(),
                                client_state::ErrorKind::PortConflict { .. }
                            ) =>
                        {
                            Ok(())
                        }
                        other => other.map_err(failed(LocalStoreOperation::RegistryWrite)),
                    }
                }
                StoreWrite::MasterRevoked { master } => match registry.revoke_master(master) {
                    Err(error)
                        if matches!(error.kind(), client_state::ErrorKind::PortConflict { .. }) =>
                    {
                        Ok(())
                    }
                    other => other.map_err(failed(LocalStoreOperation::RegistryWrite)),
                },
                // Cache writes take the other path; later kinds are not performed by this build.
                _ => Ok(()),
            },
        )
        .await
    }

    /// Moves the cache into the pool and back; a pool failure loses the cache for this run.
    async fn cache_write(&mut self, write: CacheWrite) -> Result<(), Failure> {
        let Some(mut cache) = self.cache.take() else {
            return Ok(());
        };
        let result = self
            .pool
            .run("cache-write", move || {
                let outcome = cache.apply(write);
                (cache, outcome)
            })
            .await;
        match result {
            Ok((cache, outcome)) => {
                self.cache = Some(cache);
                outcome.map_err(failed(LocalStoreOperation::CacheWrite))
            }
            Err(error) => Err((LocalStoreOperation::CacheWrite, error.to_string())),
        }
    }

    async fn blocking<T, F>(
        &mut self,
        task: &'static str,
        operation: LocalStoreOperation,
        work: F,
    ) -> Result<T, Failure>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, Failure> + Send + 'static,
    {
        match self.pool.run(task, work).await {
            Ok(outcome) => outcome,
            Err(error) => Err((operation, error.to_string())),
        }
    }

    async fn report(&mut self, master: Option<MasterId>, outcome: Result<(), Failure>) {
        if let Err((operation, message)) = outcome {
            let _ignored = self
                .reports
                .send(Internal::StoreFailed {
                    master,
                    operation,
                    message,
                })
                .await;
        }
    }
}

fn put(
    outbox: &dyn OutboxStore,
    owner: OwnerInstance,
    intent: &StoredIntent,
) -> Result<(), Failure> {
    let at = now(LocalStoreOperation::OutboxWrite)?;
    outbox
        .put_intent(owner, intent, at)
        .map_err(failed(LocalStoreOperation::OutboxWrite))
}

fn write_master(write: &StoreWrite) -> Option<MasterId> {
    match write {
        StoreWrite::PutIntent { stored: intent, .. } => Some(intent.master),
        StoreWrite::RemoveIntent { master, .. }
        | StoreWrite::MasterReady { master }
        | StoreWrite::MasterRevoked { master } => Some(*master),
        StoreWrite::Cache(write) => cache_master(write),
        _ => None,
    }
}

fn cache_master(write: &CacheWrite) -> Option<MasterId> {
    match write {
        CacheWrite::Records { master, .. }
        | CacheWrite::FeedCursor { master, .. }
        | CacheWrite::DropSession { master, .. }
        | CacheWrite::Cursor { master, .. }
        | CacheWrite::Catalog { master, .. }
        | CacheWrite::CatalogRemoved { master, .. }
        | CacheWrite::PurgeMaster { master } => Some(*master),
        _ => None,
    }
}
