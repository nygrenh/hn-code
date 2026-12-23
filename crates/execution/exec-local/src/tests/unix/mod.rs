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
    CommandStatus, Environment, ExecutionIo, NoProgress, OutputProgress, OutputSpool, OutputStream,
    RelativeDirectory, SpooledOutput, Termination,
};
use rustix::{
    io::Errno,
    process::{Pid, test_kill_process},
};

/// Upper bound for any single test wait.
const BOUND: Duration = Duration::from_secs(20);

static FIXTURES: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "hn-code-exec-local-{}-{}",
            std::process::id(),
            FIXTURES.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("fixture directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn pid(&self, name: &str) -> i32 {
        let text = std::fs::read_to_string(self.0.join(name)).expect("pid file");
        text.trim().parse().expect("pid")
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
    fail_append: bool,
    fail_publish: bool,
}

impl MemorySpool {
    fn failing_append() -> Self {
        Self {
            fail_append: true,
            ..Self::default()
        }
    }

    fn failing_publish() -> Self {
        Self {
            fail_publish: true,
            ..Self::default()
        }
    }

    fn contents(&self) -> Vec<u8> {
        self.bytes.lock().expect("spool lock").clone()
    }
}

impl OutputSpool for MemorySpool {
    fn append(&self, chunk: Vec<u8>) -> BoxFuture<'_, Result<(), exec::Error>> {
        Box::pin(async move {
            if self.fail_append {
                return Err(exec::Error::new(exec::ErrorKind::Io, "disk is full"));
            }
            self.bytes.lock().expect("spool lock").extend(chunk);
            Ok(())
        })
    }

    fn publish(&self) -> BoxFuture<'_, Result<SpooledOutput, exec::Error>> {
        Box::pin(async move {
            if self.fail_publish {
                return Err(exec::Error::new(exec::ErrorKind::Io, "disk is full"));
            }
            let bytes = self.contents();
            let size = u64::try_from(bytes.len()).expect("size");
            Ok(SpooledOutput::new(BlobDigest::of(&bytes), size, false))
        })
    }
}

#[derive(Default)]
struct Recorder {
    chunks: Mutex<Vec<(OutputStream, Vec<u8>)>>,
    cancel_on_first: Option<CancellationToken>,
}

impl OutputProgress for Recorder {
    fn output(&self, stream: OutputStream, chunk: &[u8]) {
        self.chunks
            .lock()
            .expect("recorder lock")
            .push((stream, chunk.to_vec()));
        if let Some(token) = &self.cancel_on_first {
            token.cancel();
        }
    }
}

fn executor(config: LocalExecutorConfig) -> LocalExecutor {
    LocalExecutor::new(config).expect("executor")
}

fn fast() -> LocalExecutorConfig {
    LocalExecutorConfig::default().with_kill_grace(Duration::from_millis(500))
}

fn shell(script: &str, timeout: Duration) -> CommandRequest {
    CommandRequest::new(CommandLine::shell(script).expect("script"), timeout).expect("request")
}

async fn run(
    executor: &LocalExecutor,
    root: &Path,
    request: CommandRequest,
    spool: &MemorySpool,
    progress: &dyn OutputProgress,
    token: CancellationToken,
) -> Result<CommandResult, exec::Error> {
    let io = ExecutionIo::new(spool, progress, token);
    tokio::time::timeout(BOUND, executor.execute(root, request, io))
        .await
        .expect("execution finished within the test bound")
}

async fn run_simple(
    executor: &LocalExecutor,
    root: &Path,
    request: CommandRequest,
) -> Result<CommandResult, exec::Error> {
    let spool = MemorySpool::default();
    run(
        executor,
        root,
        request,
        &spool,
        &NoProgress,
        CancellationToken::new(),
    )
    .await
}

/// A process is gone once it no longer exists or is a zombie awaiting its reaper.
fn gone(pid: i32) -> bool {
    let Some(target) = Pid::from_raw(pid) else {
        return true;
    };
    if matches!(test_kill_process(target), Err(Errno::SRCH)) {
        return true;
    }
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|stat| {
            stat.rsplit(')')
                .next()
                .is_some_and(|rest| rest.trim_start().starts_with('Z'))
        })
        .unwrap_or(true)
}

async fn assert_gone(pid: i32) {
    let end = Instant::now() + Duration::from_secs(5);
    while !gone(pid) {
        assert!(Instant::now() < end, "process {pid} survived");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn shell_command_reports_exit_code_and_both_streams_in_order() {
    let fixture = Fixture::new();
    let spool = MemorySpool::default();
    let recorder = Recorder::default();
    let request = shell("echo out; echo err >&2; exit 3", BOUND);
    let result = run(
        &executor(fast()),
        fixture.path(),
        request,
        &spool,
        &recorder,
        CancellationToken::new(),
    )
    .await
    .expect("result");
    assert_eq!(result.status(), CommandStatus::Exited { code: 3 });
    let output = result.output();
    assert!(!output.truncated());
    assert!(output.blob().is_none());
    assert_eq!(output.total_bytes(), 8);
    assert_eq!(spool.contents().len(), 8);
    let chunks = recorder.chunks.lock().expect("recorder lock");
    assert!(chunks.contains(&(OutputStream::Stdout, b"out\n".to_vec())));
    assert!(chunks.contains(&(OutputStream::Stderr, b"err\n".to_vec())));
}

#[tokio::test]
async fn argv_command_runs_in_the_confined_subdirectory() {
    let fixture = Fixture::new();
    std::fs::create_dir(fixture.path().join("sub")).expect("subdirectory");
    let line = CommandLine::argv("pwd", Vec::new()).expect("argv");
    let request = CommandRequest::new(line, BOUND)
        .expect("request")
        .with_directory(RelativeDirectory::new("sub").expect("directory"));
    let result = run_simple(&executor(fast()), fixture.path(), request)
        .await
        .expect("result");
    let expected = std::fs::canonicalize(fixture.path().join("sub")).expect("canonical");
    assert_eq!(result.status(), CommandStatus::Exited { code: 0 });
    assert_eq!(
        result.output().preview(),
        format!("{}\n", expected.display()).as_bytes()
    );
}

#[tokio::test]
async fn child_killed_by_a_foreign_signal_reports_the_signal() {
    let fixture = Fixture::new();
    let result = run_simple(
        &executor(fast()),
        fixture.path(),
        shell("kill -KILL $$", BOUND),
    )
    .await
    .expect("result");
    assert_eq!(result.status(), CommandStatus::Signaled { signal: 9 });
}

#[tokio::test]
async fn timeout_kills_the_whole_group_including_a_sleeping_grandchild() {
    let fixture = Fixture::new();
    let script = "sleep 30 & echo $! > grandchild; echo started; wait";
    let started = Instant::now();
    let result = run_simple(
        &executor(fast()),
        fixture.path(),
        shell(script, Duration::from_millis(400)),
    )
    .await
    .expect("result");
    assert!(matches!(
        result.status(),
        CommandStatus::TimedOut {
            termination: Termination::Terminated | Termination::Killed
        }
    ));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(result.output().preview(), b"started\n");
    assert_gone(fixture.pid("grandchild")).await;
}

#[tokio::test]
async fn term_ignoring_group_is_killed_after_the_grace() {
    let fixture = Fixture::new();
    let grace = Duration::from_millis(300);
    let config = LocalExecutorConfig::default().with_kill_grace(grace);
    // SIG_IGN is inherited, so the sleeping children ignore SIGTERM too.
    let script = "trap '' TERM; echo $$ > leader; while :; do sleep 0.05; done";
    let started = Instant::now();
    let result = run_simple(
        &executor(config),
        fixture.path(),
        shell(script, Duration::from_millis(300)),
    )
    .await
    .expect("result");
    assert_eq!(
        result.status(),
        CommandStatus::TimedOut {
            termination: Termination::Killed
        }
    );
    assert!(started.elapsed() >= Duration::from_millis(600));
    assert_gone(fixture.pid("leader")).await;
}

#[tokio::test]
async fn cancellation_mid_output_stops_the_group_and_keeps_partial_output() {
    let fixture = Fixture::new();
    let token = CancellationToken::new();
    let recorder = Recorder {
        cancel_on_first: Some(token.clone()),
        ..Recorder::default()
    };
    let spool = MemorySpool::default();
    let script = "echo $$ > leader; while :; do echo tick; sleep 0.05; done";
    let result = run(
        &executor(fast()),
        fixture.path(),
        shell(script, BOUND),
        &spool,
        &recorder,
        token,
    )
    .await
    .expect("result");
    assert!(matches!(
        result.status(),
        CommandStatus::Cancelled {
            termination: Termination::Terminated | Termination::Killed
        }
    ));
    assert!(spool.contents().starts_with(b"tick\n"));
    assert!(result.output().preview().starts_with(b"tick\n"));
    assert_gone(fixture.pid("leader")).await;
}

#[tokio::test]
async fn cancellation_before_a_slot_starts_nothing() {
    let fixture = Fixture::new();
    let token = CancellationToken::new();
    token.cancel();
    let spool = MemorySpool::default();
    let script = "touch started";
    let result = run(
        &executor(fast()),
        fixture.path(),
        shell(script, BOUND),
        &spool,
        &NoProgress,
        token,
    )
    .await
    .expect("result");
    assert_eq!(
        result.status(),
        CommandStatus::Cancelled {
            termination: Termination::NotStarted
        }
    );
    assert!(!fixture.path().join("started").exists());
}

#[tokio::test]
async fn output_over_the_preview_limit_publishes_the_spool_and_truncates_the_preview() {
    let fixture = Fixture::new();
    let spool = MemorySpool::default();
    let request = shell("head -c 10000 /dev/zero | tr '\\0' a", BOUND)
        .with_preview_limit(100)
        .expect("preview");
    let result = run(
        &executor(fast()),
        fixture.path(),
        request,
        &spool,
        &NoProgress,
        CancellationToken::new(),
    )
    .await
    .expect("result");
    let output = result.output();
    let full = vec![b'a'; 10_000];
    assert_eq!(result.status(), CommandStatus::Exited { code: 0 });
    assert!(output.truncated());
    assert_eq!(output.preview(), vec![b'a'; 100]);
    assert_eq!(output.total_bytes(), 10_000);
    assert_eq!(output.omitted_prefix_bytes(), 9_900);
    let blob = output.blob().expect("blob");
    assert_eq!(blob.digest(), BlobDigest::of(&full));
    assert_eq!(blob.size(), 10_000);
    assert_eq!(spool.contents(), full);
}

#[tokio::test]
async fn spool_write_failure_is_a_spool_error_after_the_group_is_stopped() {
    let fixture = Fixture::new();
    let spool = MemorySpool::failing_append();
    let script = "echo $$ > leader; echo output; sleep 30";
    let started = Instant::now();
    let error = run(
        &executor(fast()),
        fixture.path(),
        shell(script, BOUND),
        &spool,
        &NoProgress,
        CancellationToken::new(),
    )
    .await
    .expect_err("spool failure");
    assert_eq!(error.kind(), exec::ErrorKind::Spool);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_gone(fixture.pid("leader")).await;
}

#[tokio::test]
async fn spool_publish_failure_is_a_spool_error() {
    let fixture = Fixture::new();
    let spool = MemorySpool::failing_publish();
    let request = shell("head -c 5000 /dev/zero", BOUND)
        .with_preview_limit(10)
        .expect("preview");
    let error = run(
        &executor(fast()),
        fixture.path(),
        request,
        &spool,
        &NoProgress,
        CancellationToken::new(),
    )
    .await
    .expect_err("publish failure");
    assert_eq!(error.kind(), exec::ErrorKind::Spool);
}

#[tokio::test]
async fn natural_exit_kills_background_descendants_without_waiting_for_their_pipes() {
    let fixture = Fixture::new();
    let started = Instant::now();
    let result = run_simple(
        &executor(fast()),
        fixture.path(),
        shell("sleep 30 & echo $! > grandchild", BOUND),
    )
    .await
    .expect("result");
    assert_eq!(result.status(), CommandStatus::Exited { code: 0 });
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_gone(fixture.pid("grandchild")).await;
}

#[tokio::test]
async fn dropping_the_execution_kills_the_group() {
    let fixture = Fixture::new();
    let executor = executor(fast());
    let spool = MemorySpool::default();
    let io = ExecutionIo::new(&spool, &NoProgress, CancellationToken::new());
    let script = "sleep 30 & echo $! > grandchild; wait";
    let pending = executor.execute(fixture.path(), shell(script, BOUND), io);
    tokio::time::timeout(Duration::from_millis(500), pending)
        .await
        .expect_err("still running when dropped");
    assert_gone(fixture.pid("grandchild")).await;
}

#[tokio::test]
async fn an_abandoned_execution_is_confirmed_after_its_group_is_gone() {
    let fixture = Fixture::new();
    let (reaper, worker) = process_tree_base::TreeReaper::new();
    let executor = executor(fast()).with_reaper(reaper);
    let available = executor.process_slots().available();
    let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let notice = {
        let closed = std::sync::Arc::clone(&closed);
        let pid = fixture.path().join("grandchild");
        std::sync::Arc::new(move || {
            let pid = std::fs::read_to_string(&pid).expect("pid");
            let running = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
                .is_ok_and(|stat| !stat.contains(") Z "));
            closed.store(!running, std::sync::atomic::Ordering::SeqCst);
            true
        })
    };
    let spool = MemorySpool::default();
    let io =
        ExecutionIo::new(&spool, &NoProgress, CancellationToken::new()).with_closed_notice(notice);
    let script = "trap '' TERM; sleep 30 & echo $! > grandchild; wait";
    tokio::time::timeout(
        Duration::from_millis(500),
        executor.execute(fixture.path(), shell(script, BOUND), io),
    )
    .await
    .expect_err("still running when dropped");
    assert_eq!(executor.process_slots().available(), available - 1);
    tokio::time::timeout(BOUND, worker.run(std::future::ready(())))
        .await
        .expect("worker drains");
    assert!(closed.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(executor.process_slots().available(), available);
}

#[tokio::test]
async fn a_failed_execution_is_confirmed_too_and_a_finished_one_is_not() {
    let fixture = Fixture::new();
    let (reaper, worker) = process_tree_base::TreeReaper::new();
    let executor = executor(fast()).with_reaper(reaper);
    let notices = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let spool = MemorySpool::default();
    let io = || {
        let notices = std::sync::Arc::clone(&notices);
        ExecutionIo::new(&spool, &NoProgress, CancellationToken::new()).with_closed_notice(
            std::sync::Arc::new(move || {
                // Refused once, as while the caller is still ending.
                notices.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0
            }),
        )
    };
    executor
        .execute(fixture.path(), shell("true", BOUND), io())
        .await
        .expect("finished");
    let missing =
        shell("true", BOUND).with_directory(RelativeDirectory::new("missing").expect("directory"));
    executor
        .execute(fixture.path(), missing, io())
        .await
        .expect_err("missing directory");
    tokio::time::timeout(BOUND, worker.run(std::future::ready(())))
        .await
        .expect("worker drains");
    assert_eq!(notices.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn missing_file_and_escaping_directories_are_rejected_before_spawning() {
    let fixture = Fixture::new();
    let outside = Fixture::new();
    std::fs::write(fixture.path().join("file"), b"").expect("file");
    std::os::unix::fs::symlink(outside.path(), fixture.path().join("escape")).expect("symlink");
    let executor = executor(fast());
    for directory in ["missing", "file", "escape"] {
        let request = shell("touch started", BOUND)
            .with_directory(RelativeDirectory::new(directory).expect("directory"));
        let error = run_simple(&executor, fixture.path(), request)
            .await
            .expect_err(directory);
        assert_eq!(
            error.kind(),
            exec::ErrorKind::InvalidDirectory,
            "{directory}"
        );
    }
    let error = run_simple(&executor, Path::new("relative/root"), shell("true", BOUND))
        .await
        .expect_err("relative root");
    assert_eq!(error.kind(), exec::ErrorKind::InvalidDirectory);
    assert!(!outside.path().join("started").exists());
}

#[tokio::test]
async fn process_slots_bound_concurrent_executions() {
    let fixture = Fixture::new();
    let executor = executor(fast().with_max_processes(1));
    assert_eq!(executor.process_slots().capacity(), 1);
    let held = executor.process_slots().acquire().await.expect("slot");
    assert_eq!(executor.process_slots().available(), 0);
    let result = run_simple(
        &executor,
        fixture.path(),
        shell("touch started", Duration::from_millis(200)),
    )
    .await
    .expect("result");
    assert_eq!(
        result.status(),
        CommandStatus::TimedOut {
            termination: Termination::NotStarted
        }
    );
    assert!(!fixture.path().join("started").exists());
    drop(held);

    // With one slot, two runs never overlap: each holds a lock directory.
    let script = "mkdir lock || exit 9; sleep 0.2; rmdir lock";
    let (first, second) = tokio::join!(
        run_simple(&executor, fixture.path(), shell(script, BOUND)),
        run_simple(&executor, fixture.path(), shell(script, BOUND)),
    );
    assert_eq!(
        first.expect("first").status(),
        CommandStatus::Exited { code: 0 }
    );
    assert_eq!(
        second.expect("second").status(),
        CommandStatus::Exited { code: 0 }
    );
    assert_eq!(executor.process_slots().available(), 1);
}

#[tokio::test]
async fn environment_does_not_inherit_a_planted_secret() {
    let fixture = Fixture::new();
    let inherited_path =
        std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/bin:/bin"));
    // A full environment dump would overflow the bounded output preview with this
    // PATH. Emit only the facts under test, using shell builtins exclusively.
    let long_path = OsString::from("/nonexistent:".repeat(2048));
    let script = "printf 'PATH_PRESENT=%s\\nPATH_LENGTH=%s\\nSECRET_PRESENT=%s\\nSECRET_VALUE=%s\\nEXPLICIT=%s\\n' \
        \"${PATH+yes}\" \"${#PATH}\" \"${HN_CODE_PLANTED_SECRET+yes}\" \
        \"${HN_CODE_PLANTED_SECRET-}\" \"${EXPLICIT-}\"";
    for path in [inherited_path, long_path] {
        let path_length = path.len();
        let executor = executor(fast()).with_parent_environment([
            (OsString::from("PATH"), path),
            (
                OsString::from("HN_CODE_PLANTED_SECRET"),
                OsString::from("planted-secret-value"),
            ),
        ]);
        let standard = run_simple(&executor, fixture.path(), shell(script, BOUND))
            .await
            .expect("result");
        assert_eq!(standard.status(), CommandStatus::Exited { code: 0 });
        assert_eq!(
            standard.output().preview(),
            format!(
                "PATH_PRESENT=yes\nPATH_LENGTH={path_length}\nSECRET_PRESENT=\nSECRET_VALUE=\nEXPLICIT=\n"
            ).as_bytes(),
        );

        let environment = Environment::empty()
            .set("EXPLICIT", "visible")
            .expect("environment");
        let request = shell(script, BOUND).with_environment(environment);
        let explicit = run_simple(&executor, fixture.path(), request)
            .await
            .expect("result");
        assert_eq!(explicit.status(), CommandStatus::Exited { code: 0 });
        let text = String::from_utf8_lossy(explicit.output().preview()).into_owned();
        assert!(
            text.ends_with("SECRET_PRESENT=\nSECRET_VALUE=\nEXPLICIT=visible\n"),
            "{text}"
        );

        // The planted variable is real: an explicit allowlist entry passes it through.
        let environment = Environment::empty()
            .inherit("HN_CODE_PLANTED_SECRET")
            .expect("environment");
        let request = shell(script, BOUND).with_environment(environment);
        let opted_in = run_simple(&executor, fixture.path(), request)
            .await
            .expect("result");
        assert_eq!(opted_in.status(), CommandStatus::Exited { code: 0 });
        let text = String::from_utf8_lossy(opted_in.output().preview()).into_owned();
        assert!(
            text.ends_with("SECRET_PRESENT=yes\nSECRET_VALUE=planted-secret-value\nEXPLICIT=\n"),
            "{text}"
        );
    }
}

#[test]
fn zero_limits_are_rejected() {
    for config in [
        LocalExecutorConfig::default().with_max_processes(0),
        LocalExecutorConfig::default().with_max_timeout(Duration::ZERO),
        LocalExecutorConfig::default().with_kill_grace(Duration::ZERO),
        LocalExecutorConfig::default().with_drain_deadline(Duration::ZERO),
        LocalExecutorConfig::default().with_spool_deadline(Duration::ZERO),
    ] {
        let error = LocalExecutor::new(config).expect_err("invalid config");
        assert_eq!(error.kind(), ErrorKind::InvalidConfiguration);
    }
}

#[tokio::test]
async fn an_environment_that_changes_during_the_slot_wait_starts_nothing() {
    let fixture = Fixture::new();
    let executor = executor(fast());
    let mut held = Vec::new();
    while executor.process_slots().available() > 0 {
        held.push(executor.process_slots().acquire().await.expect("slot"));
    }
    let active = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let check = {
        let active = std::sync::Arc::clone(&active);
        std::sync::Arc::new(move || active.load(Ordering::SeqCst))
    };
    let spool = MemorySpool::default();
    let io =
        ExecutionIo::new(&spool, &NoProgress, CancellationToken::new()).with_launch_check(check);
    let mut run = executor.execute(fixture.path(), shell("touch started", BOUND), io);
    tokio::time::timeout(Duration::from_millis(100), &mut run)
        .await
        .expect_err("waits for a slot");
    active.store(false, Ordering::SeqCst);
    held.clear();
    let error = tokio::time::timeout(BOUND, run)
        .await
        .expect("bounded")
        .expect_err("refused");
    assert_eq!(error.kind(), exec::ErrorKind::EnvironmentChanged);
    assert!(!fixture.path().join("started").exists());
    assert!(executor.process_slots().available() > 0, "the slot is free");
}
