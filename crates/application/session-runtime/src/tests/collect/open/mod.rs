//! The collection at actor open (S3-3 §7.4): a session closed with an aged orphan loses
//! it when it next opens, within `blob_gc_lookups_on_open`, and a failure never fails
//! the open.
use crate::prelude::*;

use std::sync::{Arc, atomic::Ordering};

use base::BoxFuture;
use blobs::BlobEntry;
use session::re_exports::{BlobRef, MediaType};
use tokio::time::timeout;

use super::{GRACE, aged, orphan, stored};
use crate::{
    SessionBlobs, SessionHandle,
    tests::fixtures::{Harness, WAIT, config},
};

fn collecting(lookups: usize) -> crate::ActorConfig {
    config(|parts| {
        parts.blob_gc_grace = GRACE;
        parts.blob_gc_lookups_on_open = lookups;
    })
}

/// Answers once the actor's first loop step ran, so the open collection is done.
async fn settled(handle: &SessionHandle) {
    timeout(WAIT, handle.list_queue(0))
        .await
        .expect("answer in time")
        .expect("the actor runs");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_closed_with_an_aged_orphan_loses_it_when_it_next_opens() {
    let mut harness = Harness::new(Vec::new(), collecting(16)).await;
    let (handle, _exit) = harness.start().await;
    settled(&handle).await;
    let orphan = orphan(&harness, "left behind").await;
    harness.crash().await;
    assert!(stored(&harness).await.contains(&orphan.digest));
    aged().await;

    let (handle, _exit) = harness.start().await;
    settled(&handle).await;
    assert!(stored(&harness).await.is_empty(), "the open collected it");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_open_collection_checks_at_most_its_bound() {
    let mut harness = Harness::new(Vec::new(), collecting(2)).await;
    for body in ["one", "two", "three"] {
        orphan(&harness, body).await;
    }
    aged().await;
    let reads = Arc::clone(&harness.store.blob_reads);
    let (handle, _exit) = harness.start().await;
    settled(&handle).await;
    assert_eq!(reads.load(Ordering::SeqCst), 2, "two rows looked up");
    assert_eq!(stored(&harness).await.len(), 1, "the unchecked one is kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zero_bound_skips_the_open_collection() {
    let mut harness = Harness::new(Vec::new(), collecting(0)).await;
    let orphan = orphan(&harness, "kept").await;
    aged().await;
    let (handle, _exit) = harness.start().await;
    settled(&handle).await;
    assert_eq!(harness.store.blob_reads.load(Ordering::SeqCst), 0);
    assert!(stored(&harness).await.contains(&orphan.digest));
}

/// A blob port whose store cannot be read.
struct Broken;

impl SessionBlobs for Broken {
    fn put(
        &self,
        _media_type: MediaType,
        _bytes: Vec<u8>,
    ) -> BoxFuture<'_, Result<BlobRef, Error>> {
        Box::pin(async { Err(session_runtime_err!(Blob, "blob store broken")) })
    }

    fn list(&self) -> BoxFuture<'_, Result<Vec<BlobEntry>, Error>> {
        Box::pin(async { Err(session_runtime_err!(Blob, "blob store broken")) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blob_store_failure_at_open_is_logged_and_the_actor_runs() {
    let mut harness = Harness::new(Vec::new(), collecting(16)).await;
    harness.blobs = Some(Arc::new(Broken));
    let (handle, exit) = harness.start().await;
    settled(&handle).await;
    assert!(
        exit.is_empty(),
        "the actor is still running after a failed collection"
    );
}
