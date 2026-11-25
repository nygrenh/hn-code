//! `list_models` through a started runtime, and its shutdown with a fetch running.
use crate::prelude::*;

use std::sync::{Arc, atomic::Ordering};

use agent::ModelCatalogSource;
use catalog::{PageLimit, ProviderKind};
use tokio::time::{sleep, timeout};

use super::{AB, FakeSource, Fetch};
use crate::{
    ModelQuery,
    tests::fixtures::{Env, WAIT, shutdown},
};

fn env(source: &Arc<FakeSource>) -> Env {
    let mut env = Env::new(Vec::new());
    env.catalogs
        .register(
            ProviderKind::OpenRouter,
            Arc::clone(source) as Arc<dyn ModelCatalogSource>,
        )
        .expect("register");
    env
}

#[tokio::test(flavor = "multi_thread")]
async fn the_runtime_lists_a_registered_catalogue_only() {
    let source = FakeSource::new(vec![Fetch::Models(AB.to_vec())]);
    let env = env(&source);
    let runtime = env.start().await;
    let limit = PageLimit::try_from(1_u16).expect("limit");
    let page = timeout(
        WAIT,
        runtime.list_models(ProviderKind::OpenRouter, ModelQuery::default(), None, limit),
    )
    .await
    .expect("in time")
    .expect("page");
    assert_eq!(page.total, 2);
    assert_eq!(page.models.len(), 1);
    assert!(page.next.is_some());
    let error = runtime
        .list_models(ProviderKind::OpenAi, ModelQuery::default(), None, limit)
        .await
        .expect_err("no catalogue");
    assert!(matches!(error.kind(), ErrorKind::ModelCatalogUnavailable));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn runtime_shutdown_joins_a_running_fetch() {
    let source = FakeSource::new(vec![Fetch::Hang]);
    let env = env(&source);
    let runtime = Arc::new(env.start().await);
    let reader = {
        let runtime = Arc::clone(&runtime);
        tokio::spawn(async move {
            let limit = PageLimit::try_from(10_u16).expect("limit");
            runtime
                .list_models(ProviderKind::OpenRouter, ModelQuery::default(), None, limit)
                .await
                .map(drop)
        })
    };
    timeout(WAIT, async {
        while source.calls() == 0 {
            sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fetch started");
    // The reader holds a runtime reference; dropping it does not cancel the fetch.
    reader.abort();
    drop(reader.await);
    let runtime = Arc::into_inner(runtime).expect("sole owner");
    shutdown(runtime).await;
    assert_eq!(source.dropped.load(Ordering::SeqCst), 1, "fetch cancelled");
}
