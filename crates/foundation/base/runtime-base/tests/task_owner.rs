use std::{
    error::Error as _,
    future::pending,
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use hn_code_runtime_base::{
    BlockingPool, CancellationToken, Error, ErrorKind, ShutdownReport, TaskOwner,
};
use tokio::sync::oneshot;

const BOUND: Duration = Duration::from_secs(5);

fn capacity(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).expect("test capacity is non-zero")
}

/// Sets its flag when dropped, proving the owning task stopped.
struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn flag() -> (Arc<AtomicBool>, DropFlag) {
    let flag = Arc::new(AtomicBool::new(false));
    (Arc::clone(&flag), DropFlag(flag))
}

async fn wait_on_cancel(token: CancellationToken) -> Result<(), Error> {
    token.cancelled().await;
    Ok(())
}

async fn ignore_cancel(guard: DropFlag) -> Result<(), Error> {
    let _guard = guard;
    pending::<()>().await;
    Ok(())
}

async fn next(owner: &mut TaskOwner) -> Result<&'static str, Error> {
    tokio::time::timeout(BOUND, owner.join_next())
        .await
        .expect("join_next is bounded")
        .expect("owner has a task")
}

#[tokio::test]
async fn shutdown_drains_cooperative_tasks_before_deadline() {
    let mut owner = TaskOwner::new("test", capacity(4));
    for _ in 0..3 {
        owner.spawn("worker", wait_on_cancel).expect("spawn");
    }
    let report = owner.shutdown(Instant::now() + BOUND).await;
    assert_eq!(report.completed(), 3);
    assert!(report.is_clean());
    assert!(owner.is_empty());
}

#[tokio::test]
async fn shutdown_aborts_stragglers_at_deadline_and_leaves_no_running_task() {
    let mut owner = TaskOwner::new("test", capacity(2));
    let (stopped, guard) = flag();
    owner
        .spawn("straggler", |_token| ignore_cancel(guard))
        .expect("spawn");
    owner.spawn("worker", wait_on_cancel).expect("spawn");

    let started = Instant::now();
    let drain = Duration::from_millis(100);
    let report = owner.shutdown(started + drain).await;
    let elapsed = started.elapsed();

    assert!(elapsed >= drain, "shutdown returned before its deadline");
    assert!(
        elapsed < drain + Duration::from_secs(2),
        "shutdown overran its deadline"
    );
    assert_eq!(report.aborted(), ["straggler"]);
    assert_eq!(report.completed(), 1);
    assert!(
        stopped.load(Ordering::SeqCst),
        "aborted task still holds its state"
    );
    assert!(owner.is_empty());
    let error = report
        .into_result()
        .expect_err("aborts make shutdown unclean");
    assert_eq!(
        error.kind(),
        ErrorKind::ShutdownUnclean {
            failed: 0,
            aborted: 1
        }
    );
}

#[tokio::test]
async fn child_error_is_reported_to_owner_with_source() {
    let mut owner = TaskOwner::new("test", capacity(1));
    owner
        .spawn("failing", |_token| async {
            Err::<(), _>(std::io::Error::other("disk gone"))
        })
        .expect("spawn");
    let error = next(&mut owner).await.expect_err("failure is reported");
    assert_eq!(error.kind(), ErrorKind::TaskFailed { task: "failing" });
    assert_eq!(
        error.source().map(ToString::to_string).as_deref(),
        Some("disk gone")
    );
}

#[tokio::test]
async fn child_panic_is_reported_to_owner() {
    let mut owner = TaskOwner::new("test", capacity(1));
    owner
        .spawn("panicking", |_token| async {
            panic!("child panic");
            #[expect(unreachable_code, reason = "gives the future its output type")]
            Ok::<(), Error>(())
        })
        .expect("spawn");
    let error = next(&mut owner).await.expect_err("panic is reported");
    assert_eq!(error.kind(), ErrorKind::TaskPanicked { task: "panicking" });
}

#[tokio::test]
async fn failure_during_shutdown_is_in_report_and_makes_it_unclean() {
    let mut owner = TaskOwner::new("test", capacity(1));
    owner
        .spawn("fails-on-cancel", |token| async move {
            token.cancelled().await;
            Err::<(), _>(std::io::Error::other("flush failed"))
        })
        .expect("spawn");
    let report: ShutdownReport = owner.shutdown(Instant::now() + BOUND).await;
    let kinds: Vec<_> = report.failures().iter().map(Error::kind).collect();
    assert_eq!(
        kinds,
        [ErrorKind::TaskFailed {
            task: "fails-on-cancel"
        }]
    );
    let error = report
        .into_result()
        .expect_err("failure makes shutdown unclean");
    assert_eq!(
        error.kind(),
        ErrorKind::ShutdownUnclean {
            failed: 1,
            aborted: 0
        }
    );
    assert!(error.source().is_some(), "first failure is the source");
}

#[tokio::test]
async fn spawn_beyond_capacity_is_busy() {
    let mut owner = TaskOwner::new("test", capacity(1));
    owner.spawn("first", wait_on_cancel).expect("spawn");
    let error = owner
        .spawn("second", wait_on_cancel)
        .expect_err("owner is full");
    assert_eq!(error.kind(), ErrorKind::Busy);
    assert_eq!(owner.len(), 1);
    assert!(owner.shutdown(Instant::now() + BOUND).await.is_clean());
}

#[tokio::test]
async fn spawn_reaps_finished_successful_tasks() {
    let mut owner = TaskOwner::new("test", capacity(1));
    let (done_tx, done_rx) = oneshot::channel();
    owner
        .spawn("quick", |_token| async move {
            let _sent = done_tx.send(());
            Ok::<(), Error>(())
        })
        .expect("spawn");
    done_rx.await.expect("task ran");
    let deadline = Instant::now() + BOUND;
    loop {
        match owner.spawn("next", wait_on_cancel) {
            Ok(()) => break,
            Err(error) if error.kind() == ErrorKind::Busy && Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            Err(error) => panic!("finished task was not reaped: {error}"),
        }
    }
    assert!(owner.shutdown(Instant::now() + BOUND).await.is_clean());
}

#[tokio::test]
async fn unreported_failure_holds_capacity_until_joined() {
    let mut owner = TaskOwner::new("test", capacity(1));
    let (done_tx, done_rx) = oneshot::channel();
    owner
        .spawn("failing", |_token| async move {
            let _sent = done_tx.send(());
            Err::<(), _>(std::io::Error::other("boom"))
        })
        .expect("spawn");
    done_rx.await.expect("task ran");
    // Let the task finish after its send.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let error = owner
        .spawn("next", wait_on_cancel)
        .expect_err("failure keeps its slot");
    assert_eq!(error.kind(), ErrorKind::Busy);
    let failure = next(&mut owner)
        .await
        .expect_err("failure is still reported");
    assert_eq!(failure.kind(), ErrorKind::TaskFailed { task: "failing" });
    owner
        .spawn("next", wait_on_cancel)
        .expect("slot is free after join");
    assert!(owner.shutdown(Instant::now() + BOUND).await.is_clean());
}

#[tokio::test]
async fn parent_cancellation_propagates_to_children_and_grandchildren() {
    let parent = CancellationToken::new();
    let mut owner = TaskOwner::with_parent("child", capacity(1), &parent);
    let (cancelled_tx, cancelled_rx) = oneshot::channel();
    let (ready_tx, ready_rx) = oneshot::channel();
    owner
        .spawn("nested", |token| async move {
            let mut nested = TaskOwner::with_parent("grandchild", capacity(1), &token);
            nested.spawn("leaf", |leaf: CancellationToken| async move {
                leaf.cancelled().await;
                let _sent = cancelled_tx.send(());
                Ok::<(), Error>(())
            })?;
            let _sent = ready_tx.send(());
            token.cancelled().await;
            nested.shutdown(Instant::now() + BOUND).await.into_result()
        })
        .expect("spawn");
    // Cancel only once the grandchild owner exists.
    ready_rx.await.expect("nested owner spawned its leaf");
    parent.cancel();
    assert!(owner.token().is_cancelled());
    tokio::time::timeout(BOUND, cancelled_rx)
        .await
        .expect("leaf observes cancellation in time")
        .expect("leaf reported");
    assert_eq!(
        next(&mut owner).await.expect("nested shutdown is clean"),
        "nested"
    );
    let error = owner
        .spawn("late", wait_on_cancel)
        .expect_err("cancelled owner refuses work");
    assert_eq!(error.kind(), ErrorKind::ShuttingDown);
}

#[tokio::test]
async fn child_token_cancellation_does_not_cancel_parent() {
    let parent = CancellationToken::new();
    let child = parent.child();
    child.cancel();
    assert!(!parent.is_cancelled());
    parent.cancel();
    assert!(
        parent.child().is_cancelled(),
        "a child of a cancelled token starts cancelled"
    );
}

#[tokio::test]
async fn dropping_the_owner_aborts_tasks_without_leaking() {
    let mut owner = TaskOwner::new("test", capacity(1));
    let (held_tx, held_rx) = oneshot::channel::<()>();
    let token = owner.token().clone();
    owner
        .spawn("held", |_token| async move {
            let _held = held_tx;
            pending::<()>().await;
            Ok::<(), Error>(())
        })
        .expect("spawn");
    drop(owner);
    assert!(token.is_cancelled(), "drop cancels the token");
    let closed = tokio::time::timeout(BOUND, held_rx)
        .await
        .expect("aborted task released its state");
    assert!(closed.is_err(), "the task was aborted, not completed");
}

#[tokio::test]
async fn cancelled_shutdown_keeps_tasks_owned_and_resumes() {
    let mut owner = TaskOwner::new("test", capacity(1));
    let (stopped, guard) = flag();
    owner
        .spawn("straggler", |_token| ignore_cancel(guard))
        .expect("spawn");
    let interrupted = tokio::time::timeout(
        Duration::from_millis(50),
        owner.shutdown(Instant::now() + BOUND),
    )
    .await;
    assert!(interrupted.is_err(), "the shutdown future was cancelled");
    assert_eq!(owner.len(), 1, "the task is still owned");
    assert!(!stopped.load(Ordering::SeqCst));
    let report = owner.shutdown(Instant::now()).await;
    assert_eq!(report.aborted(), ["straggler"]);
    assert!(stopped.load(Ordering::SeqCst));
}

#[test]
fn spawn_outside_a_runtime_is_a_typed_error() {
    let mut owner = TaskOwner::new("test", capacity(1));
    let error = owner
        .spawn("orphan", wait_on_cancel)
        .expect_err("no runtime");
    assert_eq!(error.kind(), ErrorKind::NoRuntime);
}

#[test]
fn debug_output_names_the_owner_and_its_state() {
    let owner = TaskOwner::new("session-actor", capacity(3));
    let debug = format!("{owner:?}");
    assert!(
        debug.contains("session-actor") && debug.contains("capacity"),
        "{debug}"
    );
    assert!(format!("{:?}", owner.token()).contains("cancelled: false"));
}

#[test]
fn public_handles_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<TaskOwner>();
    assert_send_sync::<BlockingPool>();
    assert_send_sync::<CancellationToken>();
    assert_send_sync::<ShutdownReport>();
    assert_send_sync::<Error>();
}
