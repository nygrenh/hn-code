#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions and fixtures"
)]
#![expect(
    unused_imports,
    reason = "convention prelude import; tests use no prelude item"
)]
use crate::prelude::*;

use std::{
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use tokio::{io::AsyncReadExt, process::Command, sync::oneshot, time::timeout};

use crate::{ClosedNotice, TreeReaper, TreeWatch};

const WAIT: Duration = Duration::from_secs(10);

/// A leader that ignores SIGTERM and a descendant in the same group.
fn stubborn() -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "trap '' TERM; sleep 60 & echo ready; wait"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    command
}

async fn started(watch: &mut TreeWatch) {
    let tree = watch.spawn(&mut stubborn()).unwrap();
    let mut ready = [0; 5];
    let mut stdout = tree.take_stdout().unwrap();
    timeout(WAIT, stdout.read_exact(&mut ready))
        .await
        .unwrap()
        .unwrap();
}

/// Accepts the notice only on its `accept`th call.
fn notice(accept: u32) -> (ClosedNotice, Arc<AtomicU32>) {
    let calls = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&calls);
    let notice = Arc::new(move || counter.fetch_add(1, Ordering::SeqCst) + 1 >= accept);
    (notice, calls)
}

#[tokio::test]
async fn a_dropped_owner_is_confirmed_after_the_whole_tree_is_gone() {
    let (reaper, worker) = TreeReaper::new();
    let (notice, calls) = notice(3);
    let (held, mut released) = oneshot::channel::<()>();
    let mut watch = TreeWatch::new(Some(reaper), Some(notice));
    watch.hold(held);
    started(&mut watch).await;
    assert!(watch.tree().unwrap().alive());
    assert!(
        released
            .try_recv()
            .is_err_and(|e| e == oneshot::error::TryRecvError::Empty)
    );
    drop(watch);
    // The only reaper handle went with the watch, so the worker drains and returns.
    timeout(WAIT, worker.run(std::future::pending()))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(released.await.is_err());
}

#[tokio::test]
async fn an_operation_dropped_before_its_process_started_is_confirmed() {
    let (reaper, worker) = TreeReaper::new();
    let (notice, calls) = notice(1);
    drop(TreeWatch::new(Some(reaper), Some(notice)));
    timeout(WAIT, worker.run(std::future::pending()))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_finished_tree_gives_no_notice_and_a_living_one_goes_to_the_reaper() {
    let (reaper, worker) = TreeReaper::new();
    let (quiet, quiet_calls) = notice(1);
    let mut watch = TreeWatch::new(Some(reaper.clone()), Some(quiet));
    let tree = watch.spawn(&mut Command::new("true")).unwrap();
    timeout(WAIT, tree.wait()).await.unwrap().unwrap();
    assert!(watch.finish());

    let (loud, loud_calls) = notice(1);
    let mut watch = TreeWatch::new(Some(reaper), Some(loud));
    started(&mut watch).await;
    assert!(!watch.finish());
    timeout(WAIT, worker.run(std::future::ready(())))
        .await
        .unwrap();
    assert_eq!(quiet_calls.load(Ordering::SeqCst), 0);
    assert_eq!(loud_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_stopped_reaper_confirms_nothing() {
    let (reaper, worker) = TreeReaper::new();
    timeout(WAIT, worker.run(std::future::ready(())))
        .await
        .unwrap();
    let (notice, calls) = notice(1);
    drop(TreeWatch::new(Some(reaper), Some(notice)));
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
