//! A real `hn-code-master` on loopback with a private data directory; killed on drop.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::time::{Instant, timeout};

/// Upper bound of a master start or one admin command.
const BOUND: Duration = Duration::from_secs(60);
/// Upper bound of building `hn-code-master`; a no-op when it is fresh.
const BUILD_BOUND: Duration = Duration::from_secs(900);

/// A running master; the process is killed when this drops.
pub(super) struct Master {
    child: Child,
    data: PathBuf,
    exe: PathBuf,
}

impl Master {
    /// Starts `hn-code-master` on a free loopback port and waits for its admin socket.
    pub(super) async fn start(root: &Path) -> Self {
        let exe = build_master().await;
        let data = root.join("data");
        let stderr = std::fs::File::create(root.join("master.stderr.log")).unwrap();
        let mut command = Command::new(&exe);
        env(&mut command, &data, root);
        command
            .env("HN_CODE_LISTEN", "127.0.0.1:0")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr))
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let socket = data.join("admin.sock");
        let deadline = Instant::now() + BOUND;
        while !socket.exists() {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("master exited at startup: {status}");
            }
            assert!(Instant::now() < deadline, "master did not start in time");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Self { child, data, exe }
    }

    /// A single-use invite link from the running master.
    pub(super) async fn invite(&self) -> String {
        let mut command = Command::new(&self.exe);
        let root = self.data.parent().unwrap();
        env(&mut command, &self.data, root);
        command
            .args(["invite", "--label", "smoke"])
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let output = timeout(BOUND, command.output())
            .await
            .expect("invite finished in time")
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// Kills the master and waits for it to exit.
    pub(super) async fn stop(mut self) {
        self.child.start_kill().unwrap();
        timeout(BOUND, self.child.wait())
            .await
            .expect("master stopped in time")
            .unwrap();
    }
}

fn env(command: &mut Command, data: &Path, root: &Path) {
    command
        .env("HN_CODE_DATA_DIR", data)
        .env("HN_CODE_LOG", "debug")
        .env("HN_CODE_LOG_FILE", root.join("master.log"))
        .env_remove("HN_CODE_LISTEN")
        .env_remove("HN_CODE_ENDPOINTS")
        .env_remove("HN_CODE_MASTER_NAME");
}

/// Builds `hn-code-master` into this test's target directory and profile, so a
/// stale binary is never used, and returns its path.
async fn build_master() -> PathBuf {
    let test = std::env::current_exe().unwrap();
    // Cargo puts test binaries in `<profile>/deps` or `<profile>/build/<pkg>/<hash>/out`.
    let dir = test
        .ancestors()
        .find(|path| path.ends_with("deps") || path.ends_with("build"))
        .and_then(Path::parent)
        .unwrap();
    let profile = dir.file_name().unwrap().to_str().unwrap();
    let profile = if profile == "debug" { "dev" } else { profile };
    let mut build = Command::new(env!("CARGO"));
    build
        .args([
            "build",
            "--quiet",
            "-p",
            "hn-code-master",
            "--bin",
            "hn-code-master",
        ])
        .args(["--profile", profile])
        .arg("--target-dir")
        .arg(dir.parent().unwrap())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let status = timeout(BUILD_BOUND, build.status())
        .await
        .expect("hn-code-master built in time")
        .unwrap();
    assert!(status.success(), "hn-code-master was not built");
    let exe = dir.join(format!("hn-code-master{}", std::env::consts::EXE_SUFFIX));
    assert!(exe.exists(), "hn-code-master missing at {}", exe.display());
    exe
}

/// A git-shaped repository the master accepts as a project.
pub(super) fn repo(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git").join("HEAD"), "ref: refs/heads/trunk\n").unwrap();
    repo
}
