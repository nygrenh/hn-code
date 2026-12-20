use std::{
    future::Future,
    num::NonZeroUsize,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use hn_code_runtime_base::{BlockingPool, BlockingPoolLimits, ErrorKind};
use tokio::task::JoinHandle;

const BOUND: Duration = Duration::from_secs(5);

fn pool(workers: usize, queued: usize) -> BlockingPool {
    let workers = NonZeroUsize::new(workers).expect("test workers are non-zero");
    BlockingPool::new(BlockingPoolLimits::new(workers, queued).expect("test limits are valid"))
}

/// Starts a job that blocks until the returned sender sends or drops.
async fn blocked_job(
    pool: &BlockingPool,
) -> (
    mpsc::Sender<()>,
    JoinHandle<Result<(), hn_code_runtime_base::Error>>,
) {
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let job_pool = pool.clone();
    let job = tokio::spawn(async move {
        job_pool
            .run("blocked", move || {
                let _sent = started_tx.send(());
                let _released = release_rx.recv();
            })
            .await
    });
    tokio::time::timeout(BOUND, started_rx)
        .await
        .expect("job starts in time")
        .expect("job started");
    (release_tx, job)
}

async fn settle<T>(job: JoinHandle<T>) -> T {
    tokio::time::timeout(BOUND, job)
        .await
        .expect("job ends in time")
        .expect("job task ran")
}

#[tokio::test]
async fn run_returns_the_work_output() {
    let pool = pool(2, 0);
    assert_eq!(pool.run("sum", || 2 + 2).await.expect("run"), 4);
    pool.shutdown(Instant::now() + BOUND)
        .await
        .expect("idle pool shuts down");
}

#[tokio::test]
async fn full_pool_is_busy_instead_of_queueing() {
    let pool = pool(1, 1);
    let (release, running) = blocked_job(&pool).await;
    let mut queued = pin!(pool.run("queued", || 7));
    let mut context = Context::from_waker(Waker::noop());
    assert!(
        queued.as_mut().poll(&mut context).is_pending(),
        "call is queued"
    );
    let busy = pool.run("overflow", || 0).await.expect_err("pool is full");
    assert_eq!(busy.kind(), ErrorKind::Busy);
    assert_eq!(busy.to_string(), "blocking pool is full");
    drop(release);
    settle(running).await.expect("running job finishes");
    let output = tokio::time::timeout(BOUND, queued)
        .await
        .expect("queued job runs in time");
    assert_eq!(output.expect("queued job runs"), 7);
}

#[tokio::test]
async fn dropping_a_queued_call_frees_its_slot_and_skips_the_work() {
    let pool = pool(1, 1);
    let (release, running) = blocked_job(&pool).await;
    let ran = Arc::new(AtomicBool::new(false));
    {
        let ran = Arc::clone(&ran);
        let queued = pool.run("dropped", move || ran.store(true, Ordering::SeqCst));
        let mut queued = pin!(queued);
        let mut context = Context::from_waker(Waker::noop());
        assert!(
            queued.as_mut().poll(&mut context).is_pending(),
            "call is queued"
        );
    }
    // The freed queue slot admits another call instead of failing busy.
    {
        let mut again = pin!(pool.run("again", || ()));
        let mut context = Context::from_waker(Waker::noop());
        assert!(
            again.as_mut().poll(&mut context).is_pending(),
            "slot was freed"
        );
    }
    drop(release);
    settle(running).await.expect("running job finishes");
    pool.shutdown(Instant::now() + BOUND)
        .await
        .expect("shutdown");
    assert!(!ran.load(Ordering::SeqCst), "dropped queued work never ran");
}

#[tokio::test]
async fn run_by_times_out_when_no_worker_frees_up() {
    let pool = pool(1, 1);
    let (release, running) = blocked_job(&pool).await;
    let error = pool
        .run_by(Instant::now() + Duration::from_millis(50), "late", || ())
        .await
        .expect_err("no worker became free");
    assert_eq!(error.kind(), ErrorKind::QueueTimeout);
    drop(release);
    settle(running).await.expect("running job finishes");
}

#[tokio::test]
async fn shutdown_waits_for_work_whose_caller_stopped_waiting() {
    let pool = pool(1, 0);
    let finished = Arc::new(AtomicBool::new(false));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let job_finished = Arc::clone(&finished);
    let job_pool = pool.clone();
    let caller = tokio::spawn(async move {
        job_pool
            .run("slow", move || {
                let _sent = started_tx.send(());
                std::thread::sleep(Duration::from_millis(100));
                job_finished.store(true, Ordering::SeqCst);
            })
            .await
    });
    started_rx.await.expect("job started");
    caller.abort();
    let _aborted = caller.await;
    pool.shutdown(Instant::now() + BOUND)
        .await
        .expect("shutdown waits for the job");
    assert!(
        finished.load(Ordering::SeqCst),
        "shutdown returned before the job finished"
    );
}

#[tokio::test]
async fn shutdown_deadline_is_respected_while_work_runs() {
    let pool = pool(1, 0);
    let (release, running) = blocked_job(&pool).await;
    let started = Instant::now();
    let error = pool
        .shutdown(started + Duration::from_millis(50))
        .await
        .expect_err("work is still running");
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(error.kind(), ErrorKind::ShutdownTimeout { running: 1 });
    drop(release);
    settle(running).await.expect("running job finishes");
    pool.shutdown(Instant::now() + BOUND)
        .await
        .expect("second shutdown completes");
}

#[tokio::test]
async fn shutdown_fails_queued_callers_and_refuses_new_work() {
    let pool = pool(1, 1);
    let (release, running) = blocked_job(&pool).await;
    let queued_pool = pool.clone();
    let queued = tokio::spawn(async move { queued_pool.run("queued", || ()).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let shutdown_pool = pool.clone();
    let shutdown =
        tokio::spawn(async move { shutdown_pool.shutdown(Instant::now() + BOUND).await });
    let queued_error = settle(queued).await.expect_err("queued call is refused");
    assert_eq!(queued_error.kind(), ErrorKind::ShuttingDown);
    let late = pool
        .run("late", || ())
        .await
        .expect_err("closed pool refuses work");
    assert_eq!(late.kind(), ErrorKind::ShuttingDown);
    drop(release);
    settle(running).await.expect("running job finishes");
    settle(shutdown).await.expect("shutdown completes");
}

#[tokio::test]
async fn panicking_work_is_a_typed_error() {
    let pool = pool(1, 0);
    let error = pool
        .run("panics", || -> () { panic!("blocking panic") })
        .await
        .expect_err("panic is reported");
    assert_eq!(error.kind(), ErrorKind::TaskPanicked { task: "panics" });
    pool.run("after", || ())
        .await
        .expect("panic released its slot");
}

#[test]
fn run_outside_a_runtime_is_a_typed_error() {
    let pool = pool(1, 0);
    let mut run = pin!(pool.run("orphan", || ()));
    let mut context = Context::from_waker(Waker::noop());
    match run.as_mut().poll(&mut context) {
        Poll::Ready(Err(error)) => assert_eq!(error.kind(), ErrorKind::NoRuntime),
        other => panic!("expected NoRuntime, got {other:?}"),
    }
}

#[test]
fn oversized_limits_are_rejected() {
    let workers = NonZeroUsize::new(usize::MAX).expect("non-zero");
    let error = BlockingPoolLimits::new(workers, 0).expect_err("limits too large");
    assert_eq!(error.kind(), ErrorKind::InvalidLimits);
    let one = NonZeroUsize::MIN;
    let error = BlockingPoolLimits::new(one, usize::MAX).expect_err("sum overflows");
    assert_eq!(error.kind(), ErrorKind::InvalidLimits);
}

#[test]
fn default_limits_match_the_documented_bounds() {
    let limits = BlockingPoolLimits::default();
    assert_eq!((limits.workers().get(), limits.queued()), (16, 256));
    let debug = format!("{:?}", BlockingPool::new(limits));
    assert!(
        debug.contains("BlockingPool") && debug.contains("busy_workers"),
        "{debug}"
    );
}

#[tokio::test]
async fn run_measured_reports_the_wait_for_a_worker() {
    let pool = pool(1, 1);
    let (release, job) = blocked_job(&pool).await;
    let waiter_pool = pool.clone();
    let waiter = tokio::spawn(async move { waiter_pool.run_measured(None, "waiter", || 7).await });
    // The waiter is queued: the pool reports one busy worker and one waiter.
    tokio::time::timeout(BOUND, async {
        while pool.stats().waiting() == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("waiter queues");
    let stats = pool.stats();
    assert_eq!((stats.workers(), stats.busy(), stats.waiting()), (1, 1, 1));
    tokio::time::sleep(Duration::from_millis(30)).await;
    release.send(()).expect("release");
    settle(job).await.expect("blocked job");
    let measured = settle(waiter).await.expect("measured");
    assert_eq!(*measured.value(), 7);
    assert!(measured.queue_wait() >= Duration::from_millis(30));
    assert_eq!(pool.stats().waiting(), 0);
}

#[tokio::test]
async fn pool_wait_is_a_distinct_cause_from_slow_work() {
    let pool = pool(1, 1);
    let (release, job) = blocked_job(&pool).await;
    let error = pool
        .run_measured(
            Some(Instant::now() + Duration::from_millis(20)),
            "late",
            || (),
        )
        .await
        .expect_err("no worker frees up");
    assert_eq!(error.kind(), ErrorKind::QueueTimeout);
    release.send(()).expect("release");
    settle(job).await.expect("blocked job");
    let fast = pool.run_measured(None, "fast", || ()).await.expect("fast");
    assert!(fast.queue_wait() < Duration::from_secs(1));
}
