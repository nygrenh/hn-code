//! The client runtime behind the window: start, intents, events and shutdown.
use crate::prelude::*;

use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use client_runtime::re_exports::ClientConfig;
use client_runtime::re_exports::KeyStore;
use client_runtime::re_exports::view::{Intent, IntentId};
use client_runtime::{AttentionFeed, ClientHandle, ClientRuntime, EventStream, RuntimeConfig};
use key_store::FileKeyStore;

pub(crate) use feed::feed;

mod feed;
pub(crate) mod registry;
mod snapshot;

/// Name of the registry file inside the config directory, as the CLI writes it.
const REGISTRY_FILE: &str = "masters.json";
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

    /// Says goodbye to masters and joins every task within a short grace;
    /// failures are only logged. Later calls do nothing.
    pub(crate) async fn shutdown(self) {
        let runtime = self
            .runtime
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(runtime) = runtime
            && let Err(error) = runtime.shutdown(Instant::now() + SHUTDOWN_GRACE).await
        {
            tracing::warn!(%error, "client runtime did not stop cleanly");
        }
    }
}

/// Opens the key store and registry under `dir` and starts the runtime, which
/// connects every registered master and follows its attention feed.
///
/// Blocking file work runs on the blocking pool. No deadline: it waits only for
/// local files and the runtime's state owner.
///
/// # Errors
/// [`ErrorKind::LocalStore`] when the directory, key store or registry cannot be
/// used; [`ErrorKind::Runtime`] when the runtime does not start. Nothing keeps
/// running after an error.
pub(crate) async fn start(dir: PathBuf) -> Result<Live, Error> {
    let registry = Arc::new(registry::FileRegistry::new(dir.join(REGISTRY_FILE)));
    let reader = Arc::clone(&registry);
    let keys_path = dir.join(KEYS_DIR);
    let opened = tokio::task::spawn_blocking(move || {
        registry::create_private_dir(&dir).map_err(|error| {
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
        Ok::<_, Error>((keys, reader.entries()?.len()))
    })
    .await
    .map_err(|error| gui_err!(Runtime, "blocking task failed", error))?;
    let (keys, registered) = opened?;
    let keys: Arc<dyn KeyStore> = Arc::new(keys);
    let (runtime, events) = ClientRuntime::start(config(), keys, registry)
        .await
        .map_err(|error| {
            let message = error.to_string();
            error_base::translate(error, ErrorKind::Runtime, message)
        })?;
    Ok(Live {
        handle: runtime.handle(),
        runtime: Arc::new(Mutex::new(Some(runtime))),
        first: Arc::new(Mutex::new(Some(events))),
        registered,
    })
}

/// Runtime settings of a GUI device: default deadlines, attention followed.
fn config() -> RuntimeConfig {
    RuntimeConfig {
        client: ClientConfig {
            client_kind: String::from("gui"),
            client_name: String::from("tau-gui"),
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
