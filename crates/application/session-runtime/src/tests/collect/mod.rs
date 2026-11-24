//! Blob garbage collection in the actor (S3-3 §7.4): only aged unregistered blobs go,
//! in bounded steps, and a put racing the collection keeps its blob.
use crate::prelude::*;

use std::{collections::HashSet, sync::Arc, time::Duration};

use blobs::BlobStore;
use session::re_exports::{BlobDigest, BlobRef};
use tokio::time::{sleep, timeout};
use work_queue::ItemState;

use super::{
    adoption::{blob_turn, try_enqueue},
    fixtures::{BlobGate, Harness, WAIT, config, enqueue, text_round},
};
use crate::{BlobsCollected, CollectBlobsRequest, SessionHandle};

mod open;

const GRACE: Duration = Duration::from_millis(5);

fn request(after: Option<BlobDigest>, max_lookups: usize) -> CollectBlobsRequest {
    CollectBlobsRequest {
        after,
        max_lookups,
        grace: GRACE,
    }
}

async fn collect(handle: &SessionHandle, request: CollectBlobsRequest) -> BlobsCollected {
    timeout(WAIT, handle.collect_blobs(request))
        .await
        .expect("collect in time")
        .expect("collect")
}

async fn stored(harness: &Harness) -> HashSet<BlobDigest> {
    harness
        .blob_store()
        .list()
        .await
        .expect("list")
        .iter()
        .map(|entry| entry.info().digest())
        .collect()
}

/// Writes an unregistered blob through `harness`'s own port, as an uncommitted put does.
async fn orphan(harness: &Harness, body: &str) -> BlobRef {
    timeout(WAIT, harness.blob_port().put_text(body.to_owned()))
        .await
        .expect("put in time")
        .expect("put")
}

async fn aged() {
    sleep(GRACE * 4).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn collection_removes_aged_unregistered_blobs_and_keeps_registered_ones() {
    let long = "r".repeat(30 * 1024);
    let mut harness = Harness::new(vec![text_round(&long)], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "go").await;
    harness.wait_item(item, ItemState::is_terminal).await;
    let registered = stored(&harness).await;
    assert_eq!(registered.len(), 1, "the reply is a registered blob");
    let orphan = orphan(&harness, "orphan").await;
    aged().await;

    let collected = collect(&handle, request(None, 16)).await;
    assert_eq!(
        collected,
        BlobsCollected {
            lookups: 2,
            removed: 1,
            stopped_at: None
        }
    );
    let left = stored(&harness).await;
    assert!(!left.contains(&orphan.digest));
    assert_eq!(left, registered);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blob_within_the_grace_period_is_not_even_checked() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let young = orphan(&harness, "young").await;
    let collected = collect(
        &handle,
        CollectBlobsRequest {
            after: None,
            max_lookups: 16,
            grace: Duration::from_secs(3600),
        },
    )
    .await;
    assert_eq!(collected, BlobsCollected::default());
    assert!(stored(&harness).await.contains(&young.digest));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bounded_collection_reports_where_it_stopped_and_resumes_there() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let one = orphan(&harness, "one").await.digest;
    let two = orphan(&harness, "two").await.digest;
    let (low, high) = (one.min(two), one.max(two));
    aged().await;

    let first = collect(&handle, request(None, 1)).await;
    assert_eq!(
        first,
        BlobsCollected {
            lookups: 1,
            removed: 1,
            stopped_at: Some(low)
        }
    );
    assert_eq!(stored(&harness).await, HashSet::from([high]));
    let second = collect(&handle, request(first.stopped_at, 1)).await;
    assert_eq!(
        second,
        BlobsCollected {
            lookups: 1,
            removed: 1,
            stopped_at: None
        }
    );
    assert!(stored(&harness).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_put_of_the_same_content_during_collection_keeps_the_blob_for_its_commit() {
    let mut harness = Harness::new(vec![text_round("read")], config(|_| {})).await;
    let port = harness.blob_port();
    harness.blobs = Some(Arc::clone(&port));
    let (handle, _exit) = harness.start().await;
    let body = "the same content";
    let first = timeout(WAIT, port.put_text(body.to_owned()))
        .await
        .expect("put in time")
        .expect("put");
    aged().await;

    // The collection checks the row, finds none, and waits before removing.
    let gate = Arc::new(BlobGate::default());
    harness.store.gate_blob_read(Arc::clone(&gate));
    let collecting = tokio::spawn({
        let handle = handle.clone();
        async move { handle.collect_blobs(request(None, 16)).await }
    });
    timeout(WAIT, gate.reached.notified())
        .await
        .expect("row check reached");
    let again = timeout(WAIT, port.put_text(body.to_owned()))
        .await
        .expect("put in time")
        .expect("put");
    assert_eq!(again, first, "the same content is the same blob");
    gate.release.notify_one();
    let collected = timeout(WAIT, collecting)
        .await
        .expect("collect in time")
        .expect("task")
        .expect("collect");
    assert_eq!((collected.lookups, collected.removed), (1, 0));
    assert!(stored(&harness).await.contains(&again.digest));

    // The commit that names it registers it; later collections keep it.
    let enqueued = try_enqueue(
        &handle,
        blob_turn(again.digest, again.size),
        vec![again.clone()],
    )
    .await
    .expect("the put blob is adopted");
    harness
        .wait_item(enqueued.item.id(), ItemState::is_terminal)
        .await;
    aged().await;
    let collected = collect(&handle, request(None, 16)).await;
    assert_eq!(collected.removed, 0);
    assert!(stored(&harness).await.contains(&again.digest));
    let row = harness
        .reader()
        .await
        .blob(again.digest)
        .await
        .expect("read");
    assert_eq!(row.map(|blob| blob.digest), Some(again.digest));
}

#[tokio::test(flavor = "multi_thread")]
async fn collection_on_a_stopped_actor_is_unavailable() {
    let mut harness = Harness::new(Vec::new(), config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    harness.crash().await;
    let error = timeout(WAIT, handle.collect_blobs(request(None, 16)))
        .await
        .expect("answer in time")
        .expect_err("no actor");
    assert_eq!(error.kind(), crate::ErrorKind::Unavailable);
}
