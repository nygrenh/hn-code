//! Crash recovery, graceful shutdown and the lease fence.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use session::{
    SessionEvent, TurnEnd,
    re_exports::{Effects, InterruptReason},
};
use tokio::time::{sleep, timeout};
use work_queue::{ItemState, StateKind};

use super::fixtures::{
    Harness, WAIT, config, device, enqueue, events, exit_of, finished, hanging_round,
    idempotency_key, turn_command,
};
use crate::{EnqueueRequest, ErrorKind};

#[tokio::test(flavor = "multi_thread")]
async fn crash_after_claim_reopens_as_interrupted_without_rerunning() {
    let mut harness = Harness::new(vec![hanging_round(&["half"])], config(|_| {})).await;
    let (handle, _exit) = harness.start().await;
    let item = enqueue(&handle, "go").await;
    harness
        .wait_item(item, |state| state == &ItemState::Running)
        .await;
    harness.crash().await;
    harness.resources.released().await;
    // The crash may land before or after the first provider call.
    let calls = harness.provider.calls();
    let (handle, _exit) = harness.start().await;
    let row = harness.item(item).await;
    assert_eq!(
        row.state(),
        &ItemState::Interrupted {
            effects: Effects::None,
            reason: InterruptReason::Crash
        }
    );
    let recovered = events(&handle).await;
    assert!(
        recovered
            .iter()
            .any(|event| matches!(event, SessionEvent::Recovered(_)))
    );
    assert!(matches!(
        finished(&recovered)[..],
        [finished] if matches!(finished.end, TurnEnd::Interrupted { effects: Effects::None, .. })
    ));
    sleep(Duration::from_millis(200)).await;
    let started = events(&handle)
        .await
        .iter()
        .filter(|event| matches!(event, SessionEvent::TurnStarted(_)))
        .count();
    assert_eq!(started, 1, "nothing is re-run");
    assert_eq!(harness.provider.calls(), calls);
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_interrupts_the_running_turn_and_leaves_no_task() {
    let mut harness = Harness::new(vec![hanging_round(&["half"])], config(|_| {})).await;
    let (handle, exit) = harness.start().await;
    let item = enqueue(&handle, "go").await;
    let queued = enqueue(&handle, "later").await;
    harness
        .wait_item(item, |state| state == &ItemState::Running)
        .await;
    harness.owner.cancel();
    assert_eq!(exit_of(exit).await, Ok(()));
    let joined = timeout(WAIT, harness.owner.join_next())
        .await
        .expect("join in time");
    assert!(matches!(joined, Some(Ok(_))));
    assert!(harness.owner.is_empty());
    assert_eq!(
        harness.item(item).await.state(),
        &ItemState::Interrupted {
            effects: Effects::None,
            reason: InterruptReason::Shutdown
        }
    );
    assert_eq!(harness.item(queued).await.state(), &ItemState::Queued);
    assert!(harness.resources.all_released());
    assert_eq!(
        handle.status().current().head_seq,
        handle.index_updates().current().summary.head.seq()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_actor_fences_out_the_first() {
    let mut harness = Harness::new(vec![hanging_round(&[])], config(|_| {})).await;
    let (first, first_exit) = harness.start().await;
    let (second, _second_exit) = harness.start().await;
    let request = EnqueueRequest {
        command: turn_command("stale"),
        by: device(),
        key: idempotency_key(),
        uploads: Vec::new(),
    };
    let stale = timeout(WAIT, first.enqueue(request))
        .await
        .expect("answer in time");
    assert!(matches!(
        stale.map_err(|error| error.kind().clone()),
        Err(ErrorKind::Unavailable)
    ));
    assert_eq!(exit_of(first_exit).await, Err(ErrorKind::FenceLost));
    let accepted = enqueue(&second, "fresh").await;
    let row = harness.item(accepted).await;
    assert_ne!(row.state().kind(), StateKind::Cancelled);
}
