//! The client runtime behind the window: start, intents, events and shutdown.
use crate::prelude::*;

use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use client_cache_sqlite::SqliteClientCache;
use client_runtime::re_exports::view::{Intent, IntentId};
use client_runtime::re_exports::{ClientConfig, ClientRegistry, KeyStore};
use client_runtime::{
    AttentionFeed, ClientHandle, ClientRuntime, EventStream, RuntimeConfig, RuntimeStores,
};
use key_store::FileKeyStore;

pub(crate) use feed::feed;

pub(crate) mod feed;
mod pace;
pub(crate) mod prepare;
mod snapshot;

/// The client database inside the config directory, shared with the CLI.
const CLIENT_DB: &str = "client.db";
/// Key-store directory inside the config directory, as the CLI uses it.
const KEYS_DIR: &str = "keys";
/// How long shutdown waits for goodbyes and task joins.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// Where intents go. The runtime handle in production; a recorder in tests.
pub(crate) trait IntentSink: Send + Sync + fmt::Debug {
    /// Queues `intent` without waiting on the network.
    ///
    /// # Errors
    /// [`ErrorKind::Runtime`] when the runtime is busy or stopped; nothing was queued.
    fn submit(&self, intent: Intent) -> Result<IntentId, Error>;
}

/// A started runtime. Clones share it; the subscription is keyed by its identity.
#[derive(Clone)]
pub(crate) struct Live {
    handle: ClientHandle,
    /// Taken once, at shutdown.
    runtime: Arc<Mutex<Option<ClientRuntime>>>,
    /// The stream opened at start, so the feed misses no event; taken once.
    first: Arc<Mutex<Option<EventStream>>>,
    /// `client.db`, closed after the runtime stopped.
    store: SqliteClientCache,
    /// Masters in the registry at start.
    registered: usize,
}

impl fmt::Debug for Live {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Live")
            .field("handle", &self.handle)
            .field("registered", &self.registered)
            .finish_non_exhaustive()
    }
}

impl Hash for Live {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.runtime).hash(state);
    }
}

impl IntentSink for Live {
    fn submit(&self, intent: Intent) -> Result<IntentId, Error> {
        self.handle.intent(intent).map_err(|error| {
            let message = error.to_string();
            error_base::translate(error, ErrorKind::Runtime, message)
        })
    }
}

impl Live {
    /// Masters in the registry when the runtime started.
    pub(crate) const fn registered(&self) -> usize {
        self.registered
    }

    /// `client.db` as the master registry, for local settings such as auto-connect.
    pub(crate) fn registry(&self) -> Arc<dyn ClientRegistry> {
        Arc::new(self.store.clone())
    }

    /// The runtime handle.
    pub(crate) const fn handle(&self) -> &ClientHandle {
        &self.handle
    }

    /// The event stream opened at start, once; later callers subscribe anew.
    pub(crate) fn take_first_events(&self) -> EventStream {
        // The slot holds no invariant, so a poisoned lock is still usable.
        let first = self
            .first
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        first.unwrap_or_else(|| self.handle.events())
    }

    /// Says goodbye to masters, joins every task within a short grace and
    /// closes `client.db`; failures are only logged. Later calls do nothing.
    pub(crate) async fn shutdown(self) -> Result<(), Error> {
        let runtime = self
            .runtime
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(runtime) = runtime else {
            return Ok(());
        };
        let stopped = runtime.shutdown(Instant::now() + SHUTDOWN_GRACE).await;
        let closed = close(self.store).await;
        if let Err(error) = stopped {
            let message = error.to_string();
            return Err(error_base::translate(error, ErrorKind::Runtime, message));
        }
        closed
    }
}

/// Closes `client.db` off the async workers once the runtime released it.
async fn close(store: SqliteClientCache) -> Result<(), Error> {
    match tokio::task::spawn_blocking(move || store.close()).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            let message = error.to_string();
            Err(error_base::translate(error, ErrorKind::LocalStore, message))
        }
        Err(error) => Err(gui_err!(
            Runtime,
            "client database close task failed",
            error
        )),
    }
}

/// Opens the key store and `client.db` under `dir` and starts the runtime,
/// which connects every auto-connect master and follows its attention feed.
///
/// Blocking file work runs on the blocking pool. No deadline: it waits only for
/// local files and the runtime's state owner.
///
/// # Errors
/// [`ErrorKind::LocalStore`] when the directory, key store or `client.db`
/// cannot be used; [`ErrorKind::Runtime`] when the runtime does not start.
/// Nothing keeps running after an error.
pub(crate) async fn start(dir: PathBuf) -> Result<Live, Error> {
    let keys_path = dir.join(KEYS_DIR);
    let opened = tokio::task::spawn_blocking(move || {
        create_private_dir(&dir).map_err(|error| {
            gui_err!(
                LocalStore,
                format!("config directory {} cannot be created", dir.display()),
                error
            )
        })?;
        let keys = FileKeyStore::open(&keys_path).map_err(|error| {
            gui_err!(
                LocalStore,
                format!("key store {} cannot be opened", keys_path.display()),
                error
            )
        })?;
        let path = dir.join(CLIENT_DB);
        let store = SqliteClientCache::open(&path).map_err(|error| {
            gui_err!(
                LocalStore,
                format!("local database {} cannot be opened", path.display()),
                error
            )
        })?;
        let registered = match store.masters() {
            Ok(records) => records.len(),
            Err(error) => {
                // Nothing else holds the file yet; a close failure adds nothing.
                let _closed = store.close();
                return Err(gui_err!(
                    LocalStore,
                    "master registry cannot be read",
                    error
                ));
            }
        };
        Ok::<_, Error>((keys, store, registered))
    })
    .await
    .map_err(|error| gui_err!(Runtime, "blocking task failed", error))?;
    let (keys, store, registered) = opened?;
    let keys: Arc<dyn KeyStore> = Arc::new(keys);
    let stores = RuntimeStores {
        registry: Some(Arc::new(store.clone())),
        outbox: Some(Arc::new(store.clone())),
        cache: Some(Box::new(store.clone())),
    };
    let (runtime, events) = match ClientRuntime::start(config(), keys, stores).await {
        Ok(started) => started,
        Err(error) => {
            let message = error.to_string();
            return match close(store).await {
                Ok(()) => Err(error_base::translate(error, ErrorKind::Runtime, message)),
                Err(close_error) => Err(gui_err!(
                    LocalStore,
                    "client database could not close after runtime startup failed",
                    close_error
                )),
            };
        }
    };
    Ok(Live {
        handle: runtime.handle(),
        runtime: Arc::new(Mutex::new(Some(runtime))),
        first: Arc::new(Mutex::new(Some(events))),
        store,
        registered,
    })
}

/// Creates `dir` and missing parents, private to the user on Unix.
fn create_private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Runtime settings of a GUI device: default deadlines, attention followed.
fn config() -> RuntimeConfig {
    RuntimeConfig {
        client: ClientConfig {
            client_kind: String::from("gui"),
            client_name: String::from("hn-code-gui"),
            client_build: String::from(env!("CARGO_PKG_VERSION")),
            ..ClientConfig::default()
        },
        attention: AttentionFeed::Follow,
        ..RuntimeConfig::default()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Live>();
};
