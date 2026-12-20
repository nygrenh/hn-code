//! The shared containment owner preserves exit and cleanup across cancelled waits.
#![cfg(unix)]

use std::{process::Stdio, time::Duration};

use hn_code_process_tree_base::{ProcessTree, StopKind};
use tokio::{process::Command, time::Instant};

const BOUND: Duration = Duration::from_secs(5);

#[tokio::test]
async fn cancelled_wait_preserves_ownership_for_stop() {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "exec sleep 30"]).stdout(Stdio::null());
    let mut tree = ProcessTree::spawn(&mut command).expect("spawn");
    tokio::time::timeout(Duration::from_millis(5), tree.wait())
        .await
        .expect_err("still running at the wait deadline");
    assert!(tree.alive());
    let deadline = Instant::now() + BOUND;
    let kind = tree.stop(Instant::now(), deadline).await.expect("stop");
    assert_eq!(kind, StopKind::Killed);
    assert!(tree.exit().is_some());
    assert!(!tree.alive());
    assert_eq!(
        tree.stop(Instant::now(), deadline)
            .await
            .expect("repeat stop"),
        kind
    );
}

#[tokio::test]
async fn natural_exit_is_cached_and_can_be_disarmed() {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "exit 7"]);
    let mut tree = ProcessTree::spawn(&mut command).expect("spawn");
    let exit = tokio::time::timeout(BOUND, tree.wait())
        .await
        .expect("deadline")
        .expect("wait");
    assert_eq!(exit.code(), Some(7));
    assert_eq!(tree.exit(), Some(exit));
    assert!(tree.disarm_if_empty());
    assert_eq!(tree.wait().await.expect("cached exit"), exit);
}
