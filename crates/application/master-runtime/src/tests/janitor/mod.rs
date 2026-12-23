//! The janitor: tombstone pruning wakes feed readers (D-42), and blob garbage collection
//! removes only unregistered aged blobs, in bounded passes, periodically (D-79).
use crate::prelude::*;

use std::{collections::HashSet, path::Path, time::Duration};

use blobs::{BlobStore, PutExpect};
use blobs_fs::{FileBlobStore, FsLimits};
use catalog::TombstoneFloor;
use id_base::SessionId;
use integrity_base::BlobDigest;
use session::MAX_INLINE_TEXT_BYTES;
use tokio::time::{sleep, timeout};

use super::fixtures::{
    Env, WAIT, add_profile, config, create, enqueue, register, shutdown, text_round, wait_for,
};
use crate::{
    MasterRuntime,
    feeds::Feeds,
    janitor::{self, BlobGc},
    supervisor::CloseMode,
};

fn floor(value: u64) -> TombstoneFloor {
    TombstoneFloor::try_from(value).expect("floor")
}

fn store(env: &Env, session_id: SessionId) -> FileBlobStore {
    FileBlobStore::new(
        env.session_dir(session_id),
        env.pool.clone(),
        FsLimits::DEFAULT,
    )
    .expect("blob store")
}

async fn digests(env: &Env, session_id: SessionId) -> HashSet<BlobDigest> {
    store(env, session_id)
        .list()
        .await
        .expect("list")
        .iter()
        .map(|entry| entry.info().digest())
        .collect()
}

/// Publishes an unregistered blob, as a crash between write and commit leaves one.
async fn orphan(env: &Env, session_id: SessionId, body: &str) -> BlobDigest {
    let source = env.session_dir(session_id).join(format!("orphan-{body}"));
    std::fs::write(&source, body).expect("write source");
    let info = store(env, session_id)
        .put_file(source.clone(), PutExpect::up_to(1024))
        .await
        .expect("put orphan");
    std::fs::remove_file(&source).expect("remove source");
    info.digest()
}

/// A runtime whose blobs age after a millisecond and whose own collection waits an hour.
async fn start(env: &Env, change: impl FnOnce(&mut crate::RuntimeConfigParts)) -> MasterRuntime {
    env.try_start(config(|parts| {
        parts.blob_gc_grace = Duration::from_millis(1);
        change(parts);
    }))
    .await
    .expect("start runtime")
}

/// Opens the session's actor; the janitor collects only running sessions.
async fn open(runtime: &MasterRuntime, session_id: SessionId) {
    timeout(WAIT, runtime.actor_handle(session_id))
        .await
        .expect("open in time")
        .expect("open actor");
}

async fn run_pass(runtime: &MasterRuntime, gc: &mut BlobGc) -> janitor::PassReport {
    timeout(WAIT, gc.pass(runtime.shared(), runtime.supervisor()))
        .await
        .expect("pass in time")
        .expect("pass")
}

/// A session with a running actor.
async fn session(runtime: &MasterRuntime, env: &Env) -> SessionId {
    let project = register(runtime, env).await;
    let session_id = create(runtime, &project, None).await.parts().session_id;
    open(runtime, session_id).await;
    session_id
}

#[test]
fn a_raised_tombstone_floor_wakes_feed_watchers_and_an_unchanged_one_does_not() {
    let feeds = Feeds::new();
    let mut watch = feeds.watch();
    assert!(!janitor::wake_if_moved(&feeds, floor(3), floor(3)));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        assert!(
            timeout(Duration::from_millis(50), watch.changed())
                .await
                .is_err(),
            "no wake-up without a moved floor"
        );
        assert!(janitor::wake_if_moved(&feeds, floor(3), floor(9)));
        timeout(WAIT, watch.changed())
            .await
            .expect("woken in time")
            .expect("feed open");
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tick_with_nothing_to_prune_does_not_wake_feed_watchers() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let mut watch = runtime.feed_watch();
    janitor::tick(runtime.shared()).await.expect("tick");
    assert!(
        timeout(Duration::from_millis(100), watch.changed())
            .await
            .is_err(),
        "an unchanged floor is not announced"
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn collection_removes_unregistered_aged_blobs_and_keeps_registered_ones() {
    let long = "x".repeat(MAX_INLINE_TEXT_BYTES + 1);
    let env = Env::new(vec![text_round(&long)]);
    let runtime = start(&env, |_| {}).await;
    let project = register(&runtime, &env).await;
    let profile = add_profile(&runtime, "fake", None).await;
    let session_id = create(&runtime, &project, Some(profile.parts().profile_id))
        .await
        .parts()
        .session_id;
    enqueue(&runtime, session_id, "hi").await;
    wait_for("the long text blob", || async {
        let entry = runtime.get_session(session_id).await.ok()?;
        let summary = &entry.parts().summary;
        (summary.status == catalog::SessionStatus::Idle && summary.indexed_through.get() > 2)
            .then_some(())
    })
    .await;
    let registered = digests(&env, session_id).await;
    assert!(!registered.is_empty(), "the turn stored its text as a blob");
    let orphan = orphan(&env, session_id, "orphan").await;
    sleep(Duration::from_millis(20)).await;

    // An actor whose title job still runs skips the pass.
    let report = wait_for("a pass over an idle actor", || async {
        let report = run_pass(&runtime, &mut BlobGc::default()).await;
        (report.lookups > 0).then_some(report)
    })
    .await;
    assert_eq!(report.removed, 1);
    let left = digests(&env, session_id).await;
    assert!(!left.contains(&orphan), "the orphan is removed");
    assert_eq!(left, registered, "registered blobs stay");
    let reader = env.reader(session_id).await;
    for digest in &left {
        assert!(reader.blob(*digest).await.expect("read").is_some());
    }
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blob_younger_than_the_grace_period_is_kept() {
    let env = Env::new(Vec::new());
    let runtime = env
        .try_start(config(|parts| {
            parts.blob_gc_grace = Duration::from_secs(3600);
        }))
        .await
        .expect("start");
    let session_id = session(&runtime, &env).await;
    let young = orphan(&env, session_id, "young").await;
    let report = run_pass(&runtime, &mut BlobGc::default()).await;
    assert_eq!((report.lookups, report.removed), (0, 0));
    assert!(digests(&env, session_id).await.contains(&young));
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_pass_is_bounded_and_the_next_one_continues_where_it_stopped() {
    let env = Env::new(Vec::new());
    let runtime = start(&env, |parts| {
        parts.blob_gc_sessions_per_pass = 1;
        parts.blob_gc_lookups_per_pass = 1;
    })
    .await;
    let project = register(&runtime, &env).await;
    let first = create(&runtime, &project, None).await.parts().session_id;
    let second = create(&runtime, &project, None).await.parts().session_id;
    open(&runtime, first).await;
    open(&runtime, second).await;
    for session_id in [first, second] {
        orphan(&env, session_id, "one").await;
        orphan(&env, session_id, "two").await;
    }
    sleep(Duration::from_millis(20)).await;
    let mut gc = BlobGc::default();
    for pass in 0..4 {
        let report = run_pass(&runtime, &mut gc).await;
        assert_eq!(
            (report.sessions, report.lookups, report.removed),
            (1, 1, 1),
            "pass {pass} does one lookup in one session"
        );
    }
    assert!(digests(&env, first).await.is_empty());
    assert!(digests(&env, second).await.is_empty());
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_janitor_collects_periodically_and_stops_on_shutdown() {
    let env = Env::new(Vec::new());
    let runtime = start(&env, |parts| {
        parts.blob_gc_interval = Duration::from_millis(50);
    })
    .await;
    let session_id = session(&runtime, &env).await;
    let orphan = orphan(&env, session_id, "periodic").await;
    wait_for("the periodic collection", || async {
        (!digests(&env, session_id).await.contains(&orphan)).then_some(())
    })
    .await;
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_session_directory_is_skipped_without_being_recreated() {
    let env = Env::new(Vec::new());
    let runtime = start(&env, |_| {}).await;
    let session_id = session(&runtime, &env).await;
    let dir = env.session_dir(session_id);
    let moved = dir.with_extension("moved");
    std::fs::rename(&dir, &moved).expect("move away");
    let report = run_pass(&runtime, &mut BlobGc::default()).await;
    assert_eq!(report.removed, 0);
    assert!(!Path::new(&dir).exists(), "the directory is not recreated");
    std::fs::rename(&moved, &dir).expect("move back");
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_session_is_skipped_by_passes_and_collected_when_it_next_opens() {
    let env = Env::new(Vec::new());
    let runtime = start(&env, |_| {}).await;
    let session_id = session(&runtime, &env).await;
    timeout(
        WAIT,
        runtime.supervisor().close(session_id, CloseMode::Evict),
    )
    .await
    .expect("close in time")
    .expect("close");
    let orphan = orphan(&env, session_id, "closed").await;
    sleep(Duration::from_millis(20)).await;
    let report = run_pass(&runtime, &mut BlobGc::default()).await;
    assert_eq!(report, janitor::PassReport::default());
    assert!(digests(&env, session_id).await.contains(&orphan));
    let peeked = runtime.supervisor().peek(session_id).await.expect("peek");
    assert!(peeked.is_none(), "the pass opened no actor");

    // The next open collects it with the runtime's grace and bound.
    open(&runtime, session_id).await;
    wait_for("the collection at open", || async {
        (!digests(&env, session_id).await.contains(&orphan)).then_some(())
    })
    .await;
    shutdown(runtime).await;
}

#[test]
fn the_runtime_sets_the_actor_open_collection_and_refuses_a_zero_deadline() {
    let mut parts = config(|_| {}).parts().clone();
    parts.blob_gc_open_deadline = Duration::from_millis(700);
    parts.blob_gc_lookups_per_pass = 9;
    let actor = *crate::RuntimeConfig::try_new(parts.clone())
        .expect("config")
        .parts()
        .actor
        .parts();
    assert_eq!(
        (
            actor.blob_gc_open_deadline,
            actor.blob_gc_lookups_on_open,
            actor.blob_gc_grace
        ),
        (Duration::from_millis(700), 9, parts.blob_gc_grace)
    );
    parts.blob_gc_open_deadline = Duration::ZERO;
    let error = crate::RuntimeConfig::try_new(parts).expect_err("zero refused");
    assert_eq!(
        error.kind(),
        crate::ErrorKind::Invalid {
            field: "blob_gc_open_deadline"
        }
    );
}
