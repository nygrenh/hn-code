//! One provider kind's catalogue: the newest snapshot and a single-flight refresh.
use crate::prelude::*;

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use agent::{ModelCatalogSource, ModelDescriptor};
use catalog::ProviderKind;
use observe_base::tracing::{info, warn};
use runtime_base::{CancellationToken, TaskOwner};
use time_base::Timestamp;
use tokio::{
    sync::watch,
    time::{Instant, timeout},
};

use super::query::{CatalogFreshness, CatalogGeneration, RefreshPolicy};
use crate::startup::now;

/// The cache timing knobs of [`RuntimeConfigParts`](crate::RuntimeConfigParts).
#[derive(Clone, Copy, Debug)]
pub(crate) struct CatalogTiming {
    pub(crate) ttl: Duration,
    pub(crate) fetch_timeout: Duration,
    pub(crate) min_refresh: Duration,
}

/// A fetched catalogue, shared by every read of its generation.
#[derive(Debug)]
pub(crate) struct CatalogSnapshot {
    generation: CatalogGeneration,
    fetched_at: Timestamp,
    models: Vec<ModelDescriptor>,
}

impl CatalogSnapshot {
    pub(crate) const fn generation(&self) -> CatalogGeneration {
        self.generation
    }

    pub(crate) const fn fetched_at(&self) -> Timestamp {
        self.fetched_at
    }

    pub(crate) fn models(&self) -> &[ModelDescriptor] {
        &self.models
    }
}

/// The catalogue cache of one provider kind.
pub(crate) struct CatalogCache {
    kind: ProviderKind,
    source: Arc<dyn ModelCatalogSource>,
    timing: CatalogTiming,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    snapshot: Option<Arc<CatalogSnapshot>>,
    /// When the snapshot was fetched, on the monotonic clock.
    fetched: Option<Instant>,
    /// When the last fetch started; throttles the next one.
    attempted: Option<Instant>,
    /// Why the last fetch failed; cleared by a success.
    failure: Option<Arc<Error>>,
    /// Turns `true` when the running fetch has updated the state.
    running: Option<watch::Receiver<bool>>,
}

impl fmt::Debug for CatalogCache {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.lock();
        formatter
            .debug_struct("CatalogCache")
            .field("kind", &self.kind)
            .field(
                "generation",
                &state.snapshot.as_ref().map(|snapshot| snapshot.generation),
            )
            .field("failed", &state.failure.is_some())
            .field("fetching", &state.running.is_some())
            .finish_non_exhaustive()
    }
}

impl CatalogCache {
    pub(crate) fn new(
        kind: ProviderKind,
        source: Arc<dyn ModelCatalogSource>,
        timing: CatalogTiming,
    ) -> Self {
        Self {
            kind,
            source,
            timing,
            state: Mutex::new(State::default()),
        }
    }

    /// Returns the newest snapshot, first fetching when it is missing, expired or a
    /// refresh is asked for, unless a fetch started within `min_refresh`. A running
    /// fetch is joined rather than repeated. Dropping the future leaves the fetch to
    /// the owner.
    pub(crate) async fn read(
        self: &Arc<Self>,
        refresh: RefreshPolicy,
        owner: &Mutex<Option<TaskOwner>>,
    ) -> Result<(Arc<CatalogSnapshot>, CatalogFreshness), Error> {
        let waiting = self.plan(refresh, owner)?;
        if let Some(mut done) = waiting
            && done.wait_for(|done| *done).await.is_err()
        {
            return Err(Error::shutting_down());
        }
        self.serve()
    }

    fn plan(
        self: &Arc<Self>,
        refresh: RefreshPolicy,
        owner: &Mutex<Option<TaskOwner>>,
    ) -> Result<Option<watch::Receiver<bool>>, Error> {
        let at = Instant::now();
        let mut state = self.lock();
        let wanted = state.snapshot.is_none()
            || self.expired(&state, at)
            || refresh == RefreshPolicy::Refresh;
        if !wanted {
            return Ok(None);
        }
        if let Some(running) = &state.running {
            return Ok(Some(running.clone()));
        }
        if state
            .attempted
            .is_some_and(|attempted| at.duration_since(attempted) < self.timing.min_refresh)
        {
            return Ok(None);
        }
        let (done, running) = watch::channel(false);
        let cache = Arc::clone(self);
        owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .ok_or_else(Error::shutting_down)?
            .spawn("model-catalogue-fetch", move |token| {
                cache.fetch(done, token)
            })
            .map_err(|source| Error::runtime(source, "model catalogue fetch not started"))?;
        state.attempted = Some(at);
        state.running = Some(running.clone());
        Ok(Some(running))
    }

    fn serve(&self) -> Result<(Arc<CatalogSnapshot>, CatalogFreshness), Error> {
        let state = self.lock();
        match &state.snapshot {
            Some(snapshot) => {
                let freshness = if state.failure.is_some() || self.expired(&state, Instant::now()) {
                    CatalogFreshness::Stale
                } else {
                    CatalogFreshness::Fresh
                };
                Ok((Arc::clone(snapshot), freshness))
            }
            None => Err(match &state.failure {
                Some(failure) => master_runtime_err!(
                    ModelCatalogUnavailable,
                    "model catalogue could not be fetched",
                    Arc::clone(failure)
                ),
                None => master_runtime_err!(
                    ModelCatalogUnavailable,
                    "model catalogue could not be fetched"
                ),
            }),
        }
    }

    /// The owned fetch task: bounded by `fetch_timeout`, ended by the owner's token.
    async fn fetch(
        self: Arc<Self>,
        done: watch::Sender<bool>,
        token: CancellationToken,
    ) -> Result<(), Error> {
        let fetched = tokio::select! {
            biased;
            () = token.cancelled() => {
                self.lock().running = None;
                return Ok(());
            }
            fetched = timeout(self.timing.fetch_timeout, self.source.fetch(token.child())) => fetched,
        };
        let result = match fetched {
            Err(_elapsed) => Err(master_runtime_err!(
                Timeout,
                "model catalogue fetch timed out"
            )),
            Ok(Err(source)) => Err(master_runtime_err!(
                ModelCatalogUnavailable,
                "model catalogue fetch failed",
                source
            )),
            Ok(Ok(catalog)) => now().map(|at| (catalog, at)),
        };
        self.complete(result);
        done.send_replace(true);
        Ok(())
    }

    fn complete(&self, result: Result<(agent::ModelCatalog, Timestamp), Error>) {
        let mut state = self.lock();
        state.running = None;
        match result {
            Ok((catalog, fetched_at)) => {
                let generation = CatalogGeneration::next(
                    state.snapshot.as_ref().map(|snapshot| snapshot.generation),
                    fetched_at,
                );
                let skipped = catalog.skipped();
                let models = catalog.into_models();
                info!(
                    kind = %self.kind,
                    models = models.len(),
                    skipped,
                    generation = generation.get(),
                    "model catalogue fetched"
                );
                state.snapshot = Some(Arc::new(CatalogSnapshot {
                    generation,
                    fetched_at,
                    models,
                }));
                state.fetched = Some(Instant::now());
                state.failure = None;
            }
            Err(error) => {
                warn!(kind = %self.kind, error = %error, "model catalogue fetch failed");
                state.failure = Some(Arc::new(error));
            }
        }
    }

    fn expired(&self, state: &State, at: Instant) -> bool {
        state
            .fetched
            .is_none_or(|fetched| at.duration_since(fetched) >= self.timing.ttl)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
