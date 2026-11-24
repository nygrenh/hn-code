//! The collection at actor open (S3-3 §7.4): a session closed with an aged orphan loses
//! it when it next opens, within `blob_gc_lookups_on_open` and `blob_gc_open_deadline`,
//! and neither a failure nor a slow store holds up the actor or its shutdown.
use crate::prelude::*;

use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use base::BoxFuture;
use blobs::BlobEntry;
use session::re_exports::{BlobRef, MediaType};
use tokio::time::timeout;

use super::{GRACE, aged, orphan, stored};
use crate::{
    SessionBlobs, SessionHandle,
    tests::fixtures::{BlobGate, Exit, Harness, WAIT, config},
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

/// An actor whose open collection hangs in its first row read until `gate` releases it.
async fn hung_open(open_deadline: Duration) -> (Harness, SessionHandle, Exit, Arc<BlobGate>) {
    let mut harness = Harness::new(
        Vec::new(),
        config(|parts| {
            parts.blob_gc_grace = GRACE;
            parts.blob_gc_open_deadline = open_deadline;
        }),
    )
    .await;
    let orphan = orphan(&harness, "slow").await;
    aged().await;
    let gate = Arc::new(BlobGate::default());
    harness.store.gate_blob_read(Arc::clone(&gate));
    let (handle, exit) = harness.start().await;
    timeout(WAIT, gate.reached.notified())
        .await
        .expect("row read reached");
    assert!(stored(&harness).await.contains(&orphan.digest));
    (harness, handle, exit, gate)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_collection_past_its_deadline_stops_and_the_actor_answers() {
    let (harness, handle, _exit, gate) = hung_open(Duration::from_millis(200)).await;
    let started = Instant::now();
    settled(&handle).await;
    assert!(
        started.elapsed() < WAIT / 2,
        "answered soon after the deadline"
    );
    assert_eq!(
        stored(&harness).await.len(),
        1,
        "the unchecked orphan is kept"
    );
    gate.release.notify_one();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_during_the_open_collection_is_prompt_and_clean() {
    let (mut harness, _handle, exit, gate) = hung_open(Duration::from_secs(3600)).await;
    let started = Instant::now();
    let report = harness.owner.shutdown(Instant::now() + WAIT).await;
    assert!(
        started.elapsed() < WAIT / 2,
        "shutdown did not wait for the collection"
    );
    assert!(report.into_result().is_ok(), "nothing was aborted");
    let exit = timeout(WAIT, exit)
        .await
        .expect("exit in time")
        .expect("exit sent");
    assert_eq!(exit, Ok(()), "the actor closed cleanly");
    gate.release.notify_one();
}

#[test]
fn a_zero_open_deadline_is_refused() {
    let parts = crate::ActorConfigParts {
        blob_gc_open_deadline: Duration::ZERO,
        ..crate::ActorConfigParts::default()
    };
    let error = crate::ActorConfig::try_new(parts).expect_err("zero refused");
    assert_eq!(
        error.kind(),
        crate::ErrorKind::InvalidRequest {
            field: "blob_gc_open_deadline"
        }
    );
}
