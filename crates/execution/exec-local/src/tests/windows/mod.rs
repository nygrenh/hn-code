use crate::prelude::*;

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use base::BoxFuture;
use exec::{
    BlobDigest, CancellationToken, CommandExecutor, CommandLine, CommandRequest, CommandResult,
    CommandStatus, Environment, ExecutionIo, NoProgress, OutputSpool, SpooledOutput, Termination,
};

/// Upper bound for any single test wait.
const BOUND: Duration = Duration::from_secs(20);
/// Longer than the grandchild's delay before it writes its marker.
const MARKER_WAIT: Duration = Duration::from_secs(4);
/// A background grandchild that writes `late` after about two seconds.
const GRANDCHILD: &str = "start /B \"\" cmd /D /C \"ping -n 3 127.0.0.1 >nul & echo late>late\"";

static FIXTURES: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "tau-exec-local-{}-{}",
            std::process::id(),
            FIXTURES.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("fixture directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// Waits past the grandchild's delay and asserts it never wrote its marker.
    async fn assert_grandchild_killed(&self) {
        tokio::time::sleep(MARKER_WAIT).await;
        assert!(
            !self.0.join("late").exists(),
            "grandchild outlived the call"
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap_or_default();
    }
}

#[derive(Default)]
struct MemorySpool {
    bytes: Mutex<Vec<u8>>,
}

impl OutputSpool for MemorySpool {
    fn append(&self, chunk: Vec<u8>) -> BoxFuture<'_, Result<(), exec::Error>> {
        Box::pin(async move {
            self.bytes.lock().expect("spool lock").extend(chunk);
            Ok(())
        })
    }

    fn publish(&self) -> BoxFuture<'_, Result<SpooledOutput, exec::Error>> {
        Box::pin(async move {
            let bytes = self.bytes.lock().expect("spool lock").clone();
            let size = u64::try_from(bytes.len()).expect("size");
            Ok(SpooledOutput::new(BlobDigest::of(&bytes), size, false))
        })
    }
}

fn executor() -> LocalExecutor {
    LocalExecutor::new(LocalExecutorConfig::default()).expect("executor")
}

/// A `cmd.exe` request that also inherits what Windows programs need to start.
fn shell(script: &str, timeout: Duration) -> CommandRequest {
    let mut environment = Environment::standard();
    for key in ["SystemRoot", "windir", "ComSpec", "PATHEXT", "TEMP", "TMP"] {
        environment = environment.inherit(key).expect("environment");
    }
    CommandRequest::new(CommandLine::shell(script).expect("script"), timeout)
        .expect("request")
        .with_environment(environment)
}

async fn run(
    root: &Path,
    request: CommandRequest,
    token: CancellationToken,
) -> Result<CommandResult, exec::Error> {
    let spool = MemorySpool::default();
    let io = ExecutionIo::new(&spool, &NoProgress, token);
    tokio::time::timeout(BOUND, executor().execute(root, request, io))
        .await
        .expect("execution finished within the test bound")
}

#[tokio::test]
async fn shell_command_reports_exit_code_and_output() {
    let fixture = Fixture::new();
    let result = run(
        fixture.path(),
        shell("echo out& exit /b 3", BOUND),
        CancellationToken::new(),
    )
    .await
    .expect("result");
    assert_eq!(result.status(), CommandStatus::Exited { code: 3 });
    assert!(result.output().preview().starts_with(b"out"));
}

#[tokio::test]
async fn timeout_kills_the_whole_tree_including_a_grandchild() {
    let fixture = Fixture::new();
    let script = format!("{GRANDCHILD}& echo started& ping -n 30 127.0.0.1 >nul");
    let started = Instant::now();
    let result = run(
        fixture.path(),
        shell(&script, Duration::from_millis(500)),
        CancellationToken::new(),
    )
    .await
    .expect("result");
    assert_eq!(
        result.status(),
        CommandStatus::TimedOut {
            termination: Termination::Killed
        }
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(result.output().preview().starts_with(b"started"));
    fixture.assert_grandchild_killed().await;
}

#[tokio::test]
async fn cancellation_kills_the_whole_tree() {
    let fixture = Fixture::new();
    let token = CancellationToken::new();
    let script = format!("{GRANDCHILD}& ping -n 30 127.0.0.1 >nul");
    let canceller = token.clone();
    let (result, ()) = tokio::join!(run(fixture.path(), shell(&script, BOUND), token), async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        canceller.cancel();
    });
    assert_eq!(
        result.expect("result").status(),
        CommandStatus::Cancelled {
            termination: Termination::Killed
        }
    );
    fixture.assert_grandchild_killed().await;
}

#[tokio::test]
async fn natural_exit_kills_background_descendants() {
    let fixture = Fixture::new();
    let result = run(
        fixture.path(),
        shell(GRANDCHILD, BOUND),
        CancellationToken::new(),
    )
    .await
    .expect("result");
    assert_eq!(result.status(), CommandStatus::Exited { code: 0 });
    fixture.assert_grandchild_killed().await;
}

#[tokio::test]
async fn dropping_the_execution_kills_the_tree() {
    let fixture = Fixture::new();
    let executor = executor();
    let spool = MemorySpool::default();
    let io = ExecutionIo::new(&spool, &NoProgress, CancellationToken::new());
    let script = format!("{GRANDCHILD}& ping -n 30 127.0.0.1 >nul");
    let pending = executor.execute(fixture.path(), shell(&script, BOUND), io);
    tokio::time::timeout(Duration::from_millis(500), pending)
        .await
        .expect_err("still running when dropped");
    fixture.assert_grandchild_killed().await;
}

#[tokio::test]
async fn a_missing_program_is_a_spawn_error() {
    let fixture = Fixture::new();
    let line = CommandLine::argv("tau-exec-local-missing-program.exe", Vec::new()).expect("argv");
    let request = CommandRequest::new(line, BOUND).expect("request");
    let error = run(fixture.path(), request, CancellationToken::new())
        .await
        .expect_err("missing program");
    assert_eq!(error.kind(), exec::ErrorKind::Spawn);
}

#[tokio::test]
async fn environment_does_not_inherit_a_planted_secret() {
    let fixture = Fixture::new();
    let parent = ["SystemRoot", "windir", "ComSpec", "PATHEXT", "PATH"]
        .into_iter()
        .filter_map(|key| std::env::var_os(key).map(|value| (OsString::from(key), value)))
        .chain([(
            OsString::from("TAU_PLANTED_SECRET"),
            OsString::from("planted-secret-value"),
        )]);
    let executor = executor().with_parent_environment(parent);
    let spool = MemorySpool::default();
    let io = ExecutionIo::new(&spool, &NoProgress, CancellationToken::new());
    let result = tokio::time::timeout(
        BOUND,
        executor.execute(fixture.path(), shell("set", BOUND), io),
    )
    .await
    .expect("execution finished within the test bound")
    .expect("result");
    let text = String::from_utf8_lossy(result.output().preview()).into_owned();
    assert!(!text.contains("planted-secret-value"), "{text}");
    assert!(text.contains("SystemRoot="), "{text}");
}
