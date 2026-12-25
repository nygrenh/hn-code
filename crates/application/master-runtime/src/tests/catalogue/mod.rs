//! Model catalogue cache: single flight, TTL, throttle, timeout, stale snapshots,
//! shutdown, filtering and paging. Paused time against a scripted source.
use crate::prelude::*;

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use agent::{
    CatalogModelId, CatalogModelName, ModalitySet, ModelCatalog, ModelCatalogSource,
    ModelDescriptor, ModelParam, ModelPricing, SupportedParams,
    re_exports::{BoxFuture, CancellationToken, Price, Timestamp},
};
use catalog::{PageLimit, ProviderKind};
use tokio::{sync::Semaphore, task::yield_now, time::advance};

use crate::{
    CatalogFreshness, ModelCatalogs, ModelPageCursor, ModelQuery, ModelSearch, PageContinuation,
    RefreshPolicy,
    catalogue::{CatalogTiming, Catalogs},
};

mod runtime;

const TTL: Duration = Duration::from_secs(3600);
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
const MIN_REFRESH: Duration = Duration::from_secs(60);

/// One scripted fetch.
pub(super) enum Fetch {
    /// Succeeds with these `(id, supports tools)` models.
    Models(Vec<(&'static str, bool)>),
    /// Waits for a permit, then succeeds.
    Gated(Arc<Semaphore>, Vec<(&'static str, bool)>),
    /// Fails.
    Fail,
    /// Never resolves.
    Hang,
}

/// A source that counts fetches and the fetch futures dropped unfinished.
#[derive(Default)]
pub(super) struct FakeSource {
    script: Mutex<VecDeque<Fetch>>,
    pub(super) calls: AtomicUsize,
    pub(super) dropped: Arc<AtomicUsize>,
}

impl FakeSource {
    pub(super) fn new(script: Vec<Fetch>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            ..Self::default()
        })
    }

    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

struct DropCount(Arc<AtomicUsize>, bool);

impl DropCount {
    fn finish(mut self) {
        self.1 = true;
    }
}

impl Drop for DropCount {
    fn drop(&mut self) {
        if !self.1 {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl ModelCatalogSource for FakeSource {
    fn fetch(
        &self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<ModelCatalog, agent::Error>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let next = self
            .script
            .lock()
            .expect("script")
            .pop_front()
            .unwrap_or(Fetch::Fail);
        let guard = DropCount(Arc::clone(&self.dropped), false);
        Box::pin(async move {
            let result = match next {
                Fetch::Models(models) => Ok(catalogue(&models)),
                Fetch::Gated(gate, models) => {
                    drop(gate.acquire().await.expect("gate"));
                    Ok(catalogue(&models))
                }
                Fetch::Fail => Err(agent::Error::new(
                    agent::ErrorKind::Unavailable,
                    "fake catalogue unavailable",
                )),
                Fetch::Hang => std::future::pending().await,
            };
            guard.finish();
            result
        })
    }
}

pub(super) fn catalogue(models: &[(&str, bool)]) -> ModelCatalog {
    let models = models
        .iter()
        .map(|(id, tools)| descriptor(id, *tools))
        .collect();
    ModelCatalog::try_new(models, 0).expect("catalogue")
}

pub(super) fn descriptor(id: &str, tools: bool) -> ModelDescriptor {
    let supported = if tools {
        SupportedParams::from(ModelParam::Tools).with(ModelParam::Temperature)
    } else {
        SupportedParams::from(ModelParam::Temperature)
    };
    ModelDescriptor {
        id: CatalogModelId::try_new(id).expect("id"),
        name: CatalogModelName::try_new(format!("Name of {}", id.to_uppercase())).expect("name"),
        context_length: Some(128_000),
        max_completion_tokens: None,
        pricing: ModelPricing {
            prompt: Price::Free,
            completion: Price::Dynamic,
            input_cache_read: None,
            input_cache_write: None,
            internal_reasoning: None,
            request: None,
        },
        supported,
        reasoning: None,
        input_modalities: ModalitySet::EMPTY,
        expires_on: None,
        created: Timestamp::from_unix_millis(0).expect("time"),
    }
}

fn catalogs(source: &Arc<FakeSource>) -> Arc<Catalogs> {
    let mut sources = ModelCatalogs::new();
    sources
        .register(
            ProviderKind::OpenRouter,
            Arc::clone(source) as Arc<dyn ModelCatalogSource>,
        )
        .expect("register");
    Arc::new(Catalogs::new(
        &sources,
        CatalogTiming {
            ttl: TTL,
            fetch_timeout: FETCH_TIMEOUT,
            min_refresh: MIN_REFRESH,
        },
    ))
}

fn query(refresh: RefreshPolicy) -> ModelQuery {
    ModelQuery {
        refresh,
        ..ModelQuery::default()
    }
}

fn limit(value: u16) -> PageLimit {
    PageLimit::try_from(value).expect("limit")
}

async fn read(catalogs: &Catalogs, refresh: RefreshPolicy) -> Result<crate::ModelPage, Error> {
    catalogs
        .page(ProviderKind::OpenRouter, &query(refresh), None, limit(100))
        .await
}

fn is_unavailable(error: &Error) -> bool {
    matches!(error.kind(), ErrorKind::ModelCatalogUnavailable)
}

const AB: [(&str, bool); 2] = [("a/one", true), ("b/two", false)];

#[tokio::test(start_paused = true)]
async fn concurrent_reads_share_one_fetch() {
    let gate = Arc::new(Semaphore::new(0));
    let source = FakeSource::new(vec![Fetch::Gated(Arc::clone(&gate), AB.to_vec())]);
    let catalogs = catalogs(&source);
    let readers: Vec<_> = (0..5)
        .map(|_| {
            let catalogs = Arc::clone(&catalogs);
            tokio::spawn(async move { read(&catalogs, RefreshPolicy::Cached).await })
        })
        .collect();
    for _ in 0..10 {
        yield_now().await;
    }
    gate.add_permits(1);
    for reader in readers {
        let page = reader.await.expect("join").expect("page");
        assert_eq!(page.models.len(), 2);
    }
    assert_eq!(source.calls(), 1);
    catalogs
        .shutdown(std::time::Instant::now())
        .await
        .expect("shutdown");
}

#[tokio::test(start_paused = true)]
async fn an_expired_snapshot_is_fetched_again() {
    let source = FakeSource::new(vec![Fetch::Models(AB.to_vec()), Fetch::Models(AB.to_vec())]);
    let catalogs = catalogs(&source);
    let first = read(&catalogs, RefreshPolicy::Cached).await.expect("first");
    assert_eq!(first.freshness, CatalogFreshness::Fresh);
    read(&catalogs, RefreshPolicy::Cached)
        .await
        .expect("cached");
    assert_eq!(
        source.calls(),
        1,
        "a fresh snapshot is served from the cache"
    );
    advance(TTL).await;
    let second = read(&catalogs, RefreshPolicy::Cached)
        .await
        .expect("second");
    assert_eq!(source.calls(), 2);
    assert!(second.generation > first.generation);
    catalogs
        .shutdown(std::time::Instant::now())
        .await
        .expect("shutdown");
}

#[tokio::test(start_paused = true)]
async fn refreshes_are_throttled() {
    let source = FakeSource::new(vec![Fetch::Models(AB.to_vec()), Fetch::Models(AB.to_vec())]);
    let catalogs = catalogs(&source);
    let first = read(&catalogs, RefreshPolicy::Cached).await.expect("first");
    let throttled = read(&catalogs, RefreshPolicy::Refresh)
        .await
        .expect("throttled");
    assert_eq!(source.calls(), 1);
    assert_eq!(throttled.generation, first.generation);
    advance(MIN_REFRESH).await;
    let refreshed = read(&catalogs, RefreshPolicy::Refresh)
        .await
        .expect("refreshed");
    assert_eq!(source.calls(), 2);
    assert!(refreshed.generation > first.generation);
    catalogs
        .shutdown(std::time::Instant::now())
        .await
        .expect("shutdown");
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_first_fetch_is_unavailable_and_throttles_retries() {
    let source = FakeSource::new(vec![Fetch::Hang, Fetch::Models(AB.to_vec())]);
    let catalogs = catalogs(&source);
    let error = read(&catalogs, RefreshPolicy::Cached)
        .await
        .expect_err("timeout");
    assert!(is_unavailable(&error), "{error:?}");
    assert_eq!(
        source.dropped.load(Ordering::SeqCst),
        1,
        "timed-out fetch dropped"
    );
    let error = read(&catalogs, RefreshPolicy::Cached)
        .await
        .expect_err("throttled");
    assert!(is_unavailable(&error));
    assert_eq!(source.calls(), 1);
    advance(MIN_REFRESH).await;
    read(&catalogs, RefreshPolicy::Cached)
        .await
        .expect("retried");
    assert_eq!(source.calls(), 2);
    catalogs
        .shutdown(std::time::Instant::now())
        .await
        .expect("shutdown");
}

#[tokio::test(start_paused = true)]
async fn a_failed_refresh_serves_the_stale_snapshot() {
    let source = FakeSource::new(vec![Fetch::Models(AB.to_vec()), Fetch::Fail]);
    let catalogs = catalogs(&source);
    let first = read(&catalogs, RefreshPolicy::Cached).await.expect("first");
    advance(TTL).await;
    let stale = read(&catalogs, RefreshPolicy::Cached).await.expect("stale");
    assert_eq!(source.calls(), 2);
    assert_eq!(stale.freshness, CatalogFreshness::Stale);
    assert_eq!(stale.generation, first.generation);
    assert_eq!(stale.models.len(), 2);
    catalogs
        .shutdown(std::time::Instant::now())
        .await
        .expect("shutdown");
}

#[tokio::test(start_paused = true)]
async fn shutdown_cancels_and_joins_a_running_fetch() {
    let source = FakeSource::new(vec![Fetch::Hang]);
    let catalogs = catalogs(&source);
    let reader = {
        let catalogs = Arc::clone(&catalogs);
        tokio::spawn(async move { read(&catalogs, RefreshPolicy::Cached).await })
    };
    while source.calls() == 0 {
        yield_now().await;
    }
    catalogs
        .shutdown(std::time::Instant::now())
        .await
        .expect("clean shutdown");
    assert_eq!(
        source.dropped.load(Ordering::SeqCst),
        1,
        "fetch future dropped"
    );
    let error = reader.await.expect("join").expect_err("shut down");
    assert!(matches!(error.kind(), ErrorKind::ShuttingDown), "{error:?}");
    let error = read(&catalogs, RefreshPolicy::Refresh)
        .await
        .expect_err("closed");
    assert!(matches!(error.kind(), ErrorKind::ShuttingDown), "{error:?}");
}

#[tokio::test(start_paused = true)]
async fn a_kind_without_a_source_is_unavailable() {
    let source = FakeSource::new(Vec::new());
    let catalogs = catalogs(&source);
    let error = catalogs
        .page(
            ProviderKind::OpenAi,
            &ModelQuery::default(),
            None,
            limit(10),
        )
        .await
        .expect_err("no source");
    assert!(is_unavailable(&error));
    assert_eq!(source.calls(), 0);
}

#[tokio::test(start_paused = true)]
async fn pages_filter_and_restart_on_a_new_generation() {
    let models = vec![
        ("a/alpha", true),
        ("a/beta", false),
        ("b/alphabet", true),
        ("c/gamma", true),
        ("d/ALPHA-x", true),
    ];
    let source = FakeSource::new(vec![Fetch::Models(models.clone()), Fetch::Models(models)]);
    let catalogs = catalogs(&source);
    let query = ModelQuery {
        search: Some(ModelSearch::try_from("Alpha").expect("search")),
        require: SupportedParams::from(ModelParam::Tools),
        refresh: RefreshPolicy::Cached,
    };
    let kind = ProviderKind::OpenRouter;
    let first = catalogs
        .page(kind, &query, None, limit(2))
        .await
        .expect("first");
    let ids: Vec<_> = first.models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["a/alpha", "b/alphabet"]);
    assert_eq!(first.total, 3);
    let next = first.next.expect("more");
    let last = catalogs
        .page(kind, &query, Some(next), limit(2))
        .await
        .expect("last");
    let ids: Vec<_> = last.models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["d/ALPHA-x"], "matched by the case-folded id");
    assert_eq!(last.next, None);
    assert_eq!(last.continuation, PageContinuation::Continued);
    let past = ModelPageCursor::new(first.generation, 99);
    let empty = catalogs
        .page(kind, &query, Some(past), limit(2))
        .await
        .expect("past");
    assert!(empty.models.is_empty() && empty.next.is_none());

    advance(TTL).await;
    let restarted = catalogs
        .page(kind, &query, Some(next), limit(2))
        .await
        .expect("restart");
    assert_eq!(restarted.continuation, PageContinuation::Restarted);
    assert!(restarted.generation > first.generation);
    let first_id = restarted.models.first().map(|model| model.id.as_str());
    assert_eq!(first_id, Some("a/alpha"));
    catalogs
        .shutdown(std::time::Instant::now())
        .await
        .expect("shutdown");
}

#[test]
fn model_search_rejects_empty_long_and_control_text() {
    for text in ["", "a\nb", &"x".repeat(crate::MAX_MODEL_SEARCH_BYTES + 1)] {
        let error = ModelSearch::try_from(text).expect_err("invalid");
        assert!(matches!(
            error.kind(),
            ErrorKind::Invalid { field: "query" }
        ));
    }
    let search = ModelSearch::try_from("GPT").expect("valid");
    assert_eq!(search.as_str(), "gpt");
}

#[test]
fn a_kind_registers_one_source() {
    let source = FakeSource::new(Vec::new());
    let mut sources = ModelCatalogs::new();
    sources
        .register(ProviderKind::OpenRouter, Arc::clone(&source) as _)
        .expect("first");
    let error = sources
        .register(ProviderKind::OpenRouter, source as _)
        .expect_err("duplicate");
    assert!(matches!(
        error.kind(),
        ErrorKind::Invalid { field: "catalogs" }
    ));
    assert_eq!(
        sources.kinds().collect::<Vec<_>>(),
        [ProviderKind::OpenRouter]
    );
    assert!(format!("{sources:?}").contains("OpenRouter"));
}

#[test]
fn zero_catalogue_timings_are_rejected() {
    type Change = fn(&mut crate::RuntimeConfigParts);
    let changes: [(&str, Change); 3] = [
        ("catalog_ttl", |parts| parts.catalog_ttl = Duration::ZERO),
        ("catalog_fetch_timeout", |parts| {
            parts.catalog_fetch_timeout = Duration::ZERO;
        }),
        ("catalog_min_refresh", |parts| {
            parts.catalog_min_refresh = Duration::ZERO;
        }),
    ];
    for (field, change) in changes {
        let mut parts = crate::RuntimeConfigParts::new(
            catalog::MasterDisplayName::try_from("m").expect("name"),
            catalog::KeyStoreBackend::File,
        );
        change(&mut parts);
        let error = crate::RuntimeConfig::try_new(parts).expect_err("zero");
        assert!(
            matches!(error.kind(), ErrorKind::Invalid { field: found } if *found == *field),
            "{field}: {error:?}"
        );
    }
}
