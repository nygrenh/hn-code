//! Physical work is supervised: guard lifecycle, dropped futures and pool wait.
use std::{
    fs::Metadata,
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

use agent::{OperationEnd, Sighting, ToolArgs, ToolRegistry, ToolStatus};
use folder::{
    EntryInfo, FileLimits, FileRead, Links, Listing, OperationControl, ReadWindow, Tree,
    TreeLimits, WalkLimits, WorkspaceHandle, WorkspacePath,
};
use runtime_base::CancellationToken;

use crate::fixtures::{Fixture, error_message, pool};

/// A workspace whose reads announce themselves, then wait for a release or panic.
struct Gated {
    inner: Arc<dyn WorkspaceHandle>,
    entered: Mutex<Sender<()>>,
    release: Mutex<Receiver<bool>>,
}

impl WorkspaceHandle for Gated {
    fn root(&self) -> &Path {
        self.inner.root()
    }

    fn limits(&self) -> FileLimits {
        self.inner.limits()
    }

    fn check_directory(&self, path: &WorkspacePath) -> Result<(), folder::Error> {
        self.inner.check_directory(path)
    }

    #[expect(
        clippy::unwrap_in_result,
        clippy::panic_in_result_fn,
        reason = "test gate: the worker panic is the injected fault"
    )]
    fn read(&self, path: &WorkspacePath, window: ReadWindow) -> Result<FileRead, folder::Error> {
        self.entered.lock().unwrap().send(()).unwrap();
        let proceed = self
            .release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert!(proceed, "injected worker panic");
        self.inner.read(path, window)
    }

    fn write(&self, path: &WorkspacePath, contents: &[u8]) -> Result<(), folder::Error> {
        self.inner.write(path, contents)
    }

    fn stat(&self, path: &WorkspacePath) -> Result<Option<EntryInfo>, folder::Error> {
        self.inner.stat(path)
    }

    fn read_whole(&self, path: &WorkspacePath, limit: u64) -> Result<FileRead, folder::Error> {
        self.inner.read_whole(path, limit)
    }

    fn metadata(&self, path: &WorkspacePath, links: Links) -> Result<Metadata, folder::Error> {
        self.inner.metadata(path, links)
    }

    fn real_path(&self, path: &WorkspacePath) -> Result<WorkspacePath, folder::Error> {
        self.inner.real_path(path)
    }

    fn tree(
        &self,
        path: &WorkspacePath,
        limits: TreeLimits,
        control: &OperationControl,
    ) -> Result<Tree, folder::Error> {
        self.inner.tree(path, limits, control)
    }

    fn walk(&self, path: &WorkspacePath, limits: WalkLimits) -> Result<Listing, folder::Error> {
        self.inner.walk(path, limits)
    }
}

fn gated(fixture: &Fixture) -> (Arc<Gated>, Receiver<()>, Sender<bool>) {
    let (entered_tx, entered_rx) = channel();
    let (release_tx, release_rx) = channel();
    let workspace = Arc::new(Gated {
        inner: Arc::new(fixture.local()),
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
    });
    (workspace, entered_rx, release_tx)
}

async fn settled(fixture: &Fixture) {
    let until = Instant::now() + Duration::from_secs(10);
    while fixture.operations.active() > 0 {
        assert!(Instant::now() < until, "operation never ended");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn every_tool_registers_and_finishes_its_operation() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "needle\n");
    for (name, args) in [
        ("read_file", r#"{"path":"a.txt"}"#),
        ("search", r#"{"pattern":"needle"}"#),
        ("find_files", "{}"),
        ("edit", r#"{"path":"a.txt","old":"needle","new":"pin"}"#),
        ("write", r#"{"path":"b.txt","content":"x"}"#),
        ("run_command", r#"{"command":"true"}"#),
    ] {
        let before = fixture.operations.ended(OperationEnd::Completed);
        fixture.call(name, args).await;
        assert_eq!(fixture.operations.active(), 0, "{name}");
        assert_eq!(
            fixture.operations.ended(OperationEnd::Completed),
            before + 1,
            "{name}"
        );
    }
    assert_eq!(fixture.operations.ended(OperationEnd::Failed), 0);
    assert_eq!(fixture.operations.ended(OperationEnd::Dropped), 0);
}

#[tokio::test]
async fn a_failed_job_is_reported_as_failed() {
    let fixture = Fixture::new();
    fixture.call("read_file", r#"{"path":"missing.txt"}"#).await;
    assert_eq!(fixture.operations.ended(OperationEnd::Failed), 1);
    assert_eq!(fixture.operations.active(), 0);
}

#[tokio::test]
async fn dropping_the_future_leaves_the_job_supervised_until_it_ends() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "data");
    let (workspace, entered, release) = gated(&fixture);
    let tool = fixture.registry.get("read_file").expect("tool");
    let context = fixture.context_on(
        workspace,
        &fixture.pool,
        CancellationToken::new(),
        Duration::from_secs(30),
    );
    let args = ToolArgs::try_new(r#"{"path":"a.txt"}"#).expect("args");
    let call = tool.invoke(context, args);
    let dropped = tokio::time::timeout(Duration::from_millis(200), call).await;
    assert!(dropped.is_err(), "the read is held at the gate");
    entered
        .recv_timeout(Duration::from_secs(5))
        .expect("job started");
    // The invocation future is gone; the physical job is not.
    assert_eq!(fixture.operations.active(), 1);
    release.send(true).unwrap();
    settled(&fixture).await;
    assert_eq!(fixture.operations.ended(OperationEnd::Completed), 1);
}

#[tokio::test]
async fn a_pre_cancelled_call_never_starts_physical_work() {
    let fixture = Fixture::of_script();
    let token = CancellationToken::new();
    token.cancel();
    let outcome = fixture
        .call_with(
            "write",
            r#"{"path":"n.txt","content":"x"}"#,
            token,
            Duration::from_secs(10),
        )
        .await;
    assert_eq!(outcome.status(), &ToolStatus::Cancelled);
    assert!(!fixture.root().join("n.txt").exists());
    // The script cannot tell whether a stopped write landed.
    let seen = fixture.ledger.as_ref().expect("ledger").seen.lock();
    let seen = seen.expect("seen").first().map(|(_, sighting)| *sighting);
    assert_eq!(seen, Some(Sighting::Part(None)));
    settled(&fixture).await;
    assert_eq!(fixture.operations.ended(OperationEnd::Completed), 1);
}

#[tokio::test]
async fn a_fenced_supervisor_refuses_every_tool_without_effects() {
    let fixture = Fixture::new();
    fixture.operations.fence();
    for (name, args) in [
        ("read_file", r#"{"path":"a.txt"}"#),
        ("write", r#"{"path":"n.txt","content":"x"}"#),
        ("run_command", r#"{"command":"touch ran"}"#),
    ] {
        let outcome = fixture.call(name, args).await;
        assert_eq!(outcome.status(), &ToolStatus::Cancelled, "{name}");
    }
    assert!(!fixture.root().join("n.txt").exists());
    assert!(!fixture.root().join("ran").exists());
    assert_eq!(fixture.operations.active(), 0);
}

#[tokio::test]
async fn pool_queue_wait_is_resource_busy_not_a_timeout() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "data");
    let small = pool(1, 8);
    // Occupy the only worker until the end of the test.
    let (hold_tx, hold_rx) = channel::<()>();
    let held = small.clone();
    let blocker = tokio::spawn(async move {
        held.run("hold", move || {
            let _wait = hold_rx.recv_timeout(Duration::from_secs(10));
        })
        .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let tool = fixture.registry.get("read_file").expect("tool");
    let context = fixture.context_on(
        Arc::new(fixture.local()),
        &small,
        CancellationToken::new(),
        Duration::from_millis(300),
    );
    let args = ToolArgs::try_new(r#"{"path":"a.txt"}"#).expect("args");
    let outcome = tool.invoke(context, args).await.expect("outcome");
    let message = error_message(&outcome);
    assert!(message.contains("no blocking worker"), "{message}");
    assert!(outcome.result().is_none());
    assert_eq!(fixture.operations.active(), 0);
    hold_tx.send(()).unwrap();
    blocker.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_started_job_that_outlives_the_deadline_is_a_timeout() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "data");
    let (workspace, entered, release) = gated(&fixture);
    let tool = fixture.registry.get("read_file").expect("tool");
    let context = fixture.context_on(
        workspace,
        &fixture.pool,
        CancellationToken::new(),
        Duration::from_millis(300),
    );
    let args = ToolArgs::try_new(r#"{"path":"a.txt"}"#).expect("args");
    let outcome = tool.invoke(context, args).await.expect("outcome");
    assert_eq!(outcome.status(), &ToolStatus::TimedOut);
    entered
        .recv_timeout(Duration::from_secs(5))
        .expect("job started");
    // The timed-out job is still owned until it returns.
    assert_eq!(fixture.operations.active(), 1);
    release.send(true).unwrap();
    settled(&fixture).await;
}

#[tokio::test]
async fn a_panicking_job_is_an_internal_error_and_a_dropped_operation() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "data");
    let (workspace, _entered, release) = gated(&fixture);
    release.send(false).unwrap();
    let tool = fixture.registry.get("read_file").expect("tool");
    let context = fixture.context_on(
        workspace,
        &fixture.pool,
        CancellationToken::new(),
        Duration::from_secs(10),
    );
    let args = ToolArgs::try_new(r#"{"path":"a.txt"}"#).expect("args");
    let error = tool.invoke(context, args).await.expect_err("join failure");
    assert_eq!(error.kind(), agent::ErrorKind::Internal);
    settled(&fixture).await;
    assert_eq!(fixture.operations.ended(OperationEnd::Dropped), 1);
}

#[tokio::test]
async fn a_count_past_the_deadline_is_a_timeout_without_a_number() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "needle");
    let (workspace, _entered, release) = gated(&fixture);
    let tool = fixture.registry.get("search").expect("tool");
    let context = fixture.context_on(
        workspace,
        &fixture.pool,
        CancellationToken::new(),
        Duration::from_millis(300),
    );
    let args = ToolArgs::try_new(r#"{"pattern":"needle","count_only":true}"#).expect("args");
    let outcome = tool.invoke(context, args).await.expect("outcome");
    assert_eq!(outcome.status(), &ToolStatus::TimedOut);
    assert!(outcome.result().is_none());
    release.send(true).unwrap();
    settled(&fixture).await;
}
