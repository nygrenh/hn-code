//! The real `hn-code-master` binary started, inspected and stopped through `process_base`.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use process_base::{InviteRequest, LocalMaster, LocalMasterStatus, StopOutcome};

use crate::common::{Dirs, MASTER_EXE};

const START_BOUND: Duration = Duration::from_secs(60);

fn master() -> LocalMaster {
    LocalMaster::at(MASTER_EXE)
}

/// Stops the master of a data directory when the test ends, even on failure.
struct Stop(PathBuf);

impl Drop for Stop {
    fn drop(&mut self) {
        let _stopped = master().stop(&self.0);
    }
}

/// A data directory the master accepts: private to the owner.
fn private_dir(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work).await.unwrap()
}

async fn start(data: &Path) -> Result<String, process_base::Error> {
    let data = data.to_path_buf();
    blocking(move || master().start_background(&data, START_BOUND, InviteRequest::Mint))
        .await
        .map(|uri| uri.unwrap())
}

async fn status(data: &Path) -> LocalMasterStatus {
    let data = data.to_path_buf();
    blocking(move || master().status(&data).unwrap()).await
}

/// The address a starting master prints once it has bound and published it.
async fn announced(dirs: &Dirs) -> String {
    let deadline = Instant::now() + START_BOUND;
    loop {
        let logs = dirs.logs();
        let rest = logs.split_once("hn-code-master listening on ws://");
        if let Some((address, _)) = rest.and_then(|(_, rest)| rest.split_once(' ')) {
            return address.to_owned();
        }
        assert!(Instant::now() < deadline, "no address: {logs}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn background_start_status_restart_and_stop_reuse_one_port() {
    let dirs = Dirs::new();
    let data = dirs.data();
    let _stop = Stop(data.clone());
    assert_eq!(status(&data).await, LocalMasterStatus::Stopped);

    let link = start(&data).await.unwrap();
    assert!(link.starts_with("hn-code://pair?"), "{link}");
    let LocalMasterStatus::Running(first) = status(&data).await else {
        panic!("master not running after start");
    };
    assert!(first.pid().is_some());
    assert!(first.listen().ip().is_loopback());
    let config = std::fs::read_to_string(data.join("master.toml")).unwrap();
    assert!(
        config.contains(&format!("listen = \"{}\"", first.listen())),
        "{config}"
    );

    let known = dirs.known_entries();
    for name in ["master.toml", "master.addr", "logs", "environments"] {
        assert!(known.iter().any(|entry| entry == name), "{name}: {known:?}");
    }

    // Already running: a second start reuses the master and mints a fresh invite.
    let again = start(&data).await.unwrap();
    assert_ne!(again, link);
    let LocalMasterStatus::Running(second) = status(&data).await else {
        panic!("master stopped by a second start");
    };
    assert_eq!(second.pid(), first.pid());

    let stopping = data.clone();
    let outcome = blocking(move || master().stop(&stopping).unwrap()).await;
    assert_eq!(outcome, StopOutcome::Stopped { pid: first.pid() });
    assert_eq!(status(&data).await, LocalMasterStatus::Stopped);
    let stopping = data.clone();
    let outcome = blocking(move || master().stop(&stopping).unwrap()).await;
    assert_eq!(outcome, StopOutcome::NotRunning);

    // The persisted port survives a restart, so a paired client still finds the master.
    start(&data).await.unwrap();
    let LocalMasterStatus::Running(restarted) = status(&data).await else {
        panic!("master not running after restart");
    };
    assert_eq!(restarted.listen(), first.listen());
}

#[tokio::test(flavor = "multi_thread")]
async fn background_without_invite_reports_status_and_prints_no_link() {
    let dirs = Dirs::new();
    let _stop = Stop(dirs.data());
    for round in 0..2 {
        let run = dirs.master(&["background"]).await;
        assert_eq!(run.code, 0, "{run:?}");
        assert!(run.stdout.is_empty(), "{run:?}");
        let expected = if round == 0 {
            "started"
        } else {
            "already running"
        };
        assert!(run.stderr.contains(expected), "{run:?}");
        assert!(run.stderr.contains("hn-code-master invite"), "{run:?}");
    }
    let locked = dirs.master(&["serve"]).await;
    assert_eq!(locked.code, 3, "{locked:?}");
    assert!(locked.stderr.contains("(pid "), "{locked:?}");
    assert!(locked.stderr.contains("hn-code-master stop"), "{locked:?}");
    let status = dirs.master(&["status"]).await;
    assert!(status.stdout.contains("master running"), "{status:?}");
    let stopped = dirs.master(&["stop"]).await;
    assert!(stopped.stdout.contains("master stopped"), "{stopped:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_taken_port_fails_fast_naming_the_port_and_the_fix() {
    let dirs = Dirs::new();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    private_dir(&dirs.data());
    std::fs::write(
        dirs.data().join("master.toml"),
        format!("listen = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();
    let begun = Instant::now();
    let error = start(&dirs.data()).await.unwrap_err();
    let message = error.to_string();
    assert!(message.contains(&port.to_string()), "{message}");
    assert!(message.contains("master.toml"), "{message}");
    assert!(begun.elapsed() < Duration::from_secs(20), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_too_long_data_directory_fails_fast_with_a_human_message() {
    let dirs = Dirs::new();
    let data = dirs.path().join("x".repeat(60)).join("y".repeat(60));
    let begun = Instant::now();
    let error = start(&data).await.unwrap_err();
    let message = error.to_string();
    assert!(message.contains("too long"), "{message}");
    assert!(message.contains("shorter"), "{message}");
    assert!(begun.elapsed() < Duration::from_secs(20), "{message}");
}

#[tokio::test(flavor = "multi_thread")]
async fn status_reports_the_address_the_master_really_bound() {
    let dirs = Dirs::new();
    let master = dirs.start_master("status-bound").await;
    let address = announced(&dirs).await;
    let status = dirs.master(&["status", "--porcelain"]).await;
    assert!(
        status.stdout.contains(&format!("listen={address}")),
        "{status:?}"
    );
    assert!(master.terminate().await.success());
    assert!(!dirs.data().join("master.addr").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_foreground_master_with_a_too_long_data_directory_fails_with_a_human_message() {
    let dirs = Dirs::new();
    let data = dirs.path().join("x".repeat(60)).join("y".repeat(60));
    let data = data.to_str().unwrap().to_owned();
    let run = dirs.master(&["serve", "--data-dir", &data]).await;
    assert_eq!(run.code, 2, "{run:?}");
    assert!(
        run.stderr.contains("too long") && run.stderr.contains("shorter"),
        "{run:?}"
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_open_data_directory_is_refused_with_the_reason_and_never_chmodded() {
    use std::os::unix::fs::PermissionsExt;
    let dirs = Dirs::new();
    let data = dirs.data();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();

    let run = dirs.master(&["serve"]).await;
    assert_eq!(run.code, 4, "{run:?}");
    assert!(run.stderr.contains("mode 0755"), "{run:?}");
    assert!(run.stderr.contains("chmod 700"), "{run:?}");

    let message = start(&data).await.unwrap_err().to_string();
    assert!(
        message.contains("mode 0755") && message.contains("chmod 700"),
        "{message}"
    );
    let mode = std::fs::metadata(&data).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755, "an existing directory must not be repaired");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_new_data_directory_is_created_private() {
    use std::os::unix::fs::PermissionsExt;
    let dirs = Dirs::new();
    let _stop = Stop(dirs.data());
    start(&dirs.data()).await.unwrap();
    let mode = std::fs::metadata(dirs.data()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}
