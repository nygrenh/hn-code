//! Provider model catalogues (D-8): fetched by the master, cached in memory, paged.
//!
//! Each kind with a registered source has one cache. Fetches run as tasks of one owner
//! that [`Catalogs::shutdown`] cancels and joins; a request never owns a fetch.
use crate::prelude::*;

use std::{
    collections::HashMap,
    num::NonZeroUsize,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use catalog::{PageLimit, ProviderKind};
use runtime_base::TaskOwner;

pub(crate) use cache::CatalogTiming;
pub use query::{
    CatalogFreshness, CatalogGeneration, MAX_MODEL_SEARCH_BYTES, ModelPage, ModelPageCursor,
    ModelQuery, ModelSearch, PageContinuation, RefreshPolicy,
};
pub use sources::ModelCatalogs;

use cache::CatalogCache;

mod cache;
mod query;
mod sources;

/// Every kind's catalogue cache and the owner of their fetch tasks.
#[derive(Debug)]
pub(crate) struct Catalogs {
    caches: HashMap<ProviderKind, Arc<CatalogCache>>,
    owner: Mutex<Option<TaskOwner>>,
}

impl Catalogs {
    pub(crate) fn new(sources: &ModelCatalogs, timing: CatalogTiming) -> Self {
        let caches: HashMap<_, _> = sources
            .sources()
            .iter()
            .map(|(kind, source)| {
                let cache = CatalogCache::new(*kind, Arc::clone(source), timing);
                (*kind, Arc::new(cache))
            })
            .collect();
        // One running fetch per cache, plus one finishing after it cleared its slot.
        let capacity =
            NonZeroUsize::new(caches.len().saturating_mul(2)).unwrap_or(NonZeroUsize::MIN);
        Self {
            caches,
            owner: Mutex::new(Some(TaskOwner::new("model-catalogues", capacity))),
        }
    }

    /// Cuts one page of `kind`'s catalogue.
    pub(crate) async fn page(
        &self,
        kind: ProviderKind,
        query: &ModelQuery,
        after: Option<ModelPageCursor>,
        limit: PageLimit,
    ) -> Result<ModelPage, Error> {
        let cache = self.caches.get(&kind).ok_or_else(|| {
            master_runtime_err!(
                ModelCatalogUnavailable,
                "model catalogue is not available for this provider"
            )
        })?;
        if self
            .owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
        {
            return Err(Error::shutting_down());
        }
        let (snapshot, freshness) = cache.read(query.refresh, &self.owner).await?;
        Ok(query::cut(&snapshot, freshness, query, after, limit))
    }

    /// Cancels running fetches and joins them; later reads fail `ShuttingDown`.
    pub(crate) async fn shutdown(&self, deadline: Instant) -> Result<(), Error> {
        let owner = self
            .owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut owner) = owner else {
            return Ok(());
        };
        owner
            .shutdown(deadline)
            .await
            .into_result()
            .map_err(|source| Error::runtime(source, "model catalogue fetches did not stop"))
    }
}
