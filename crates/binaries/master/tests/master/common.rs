//! Subprocess fixtures with private directories and bounded waits.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

use process_base::KnownEntry;
use tempfile::TempDir;
use tokio::{io::AsyncWriteExt, process::Child};

/// Upper bound of one short command.
pub(crate) const RUN_BOUND: Duration = Duration::from_secs(60);
/// Upper bound of a master start or stop.
const MASTER_BOUND: Duration = Duration::from_secs(90);

pub(crate) const MASTER_EXE: &str = env!("CARGO_BIN_EXE_hn-code-master");

/// What one run printed and how it exited.
#[derive(Debug)]
pub(crate) struct Run {
    pub(crate) code: i32,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

impl Run {
    pub(crate) fn json(&self) -> serde_json::Value {
        assert_eq!(self.code, 0, "{self:?}");
        serde_json::from_str(self.stdout.trim()).unwrap_or_else(|error| panic!("{error}: {self:?}"))
    }
}

/// A private root with a data directory, a CLI config directory and log files.
pub(crate) struct Dirs {
    root: TempDir,
}

impl Dirs {
    pub(crate) fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        self.root.path()
    }

    pub(crate) fn data(&self) -> PathBuf {
        self.root.path().join("data")
    }

    pub(crate) fn config(&self) -> PathBuf {
        self.root.path().join("config")
    }

    /// Programs only the master finds, before those on `PATH`.
    pub(crate) fn programs(&self) -> PathBuf {
        self.root.path().join("programs")
    }

    pub(crate) fn master_log(&self) -> PathBuf {
        self.root.path().join("master.log")
    }

    /// Every log and stderr capture written so far, concatenated.
    pub(crate) fn logs(&self) -> String {
        let mut text = String::new();
        for entry in std::fs::read_dir(self.root.path()).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "log") {
                text.push_str(&std::fs::read_to_string(&path).unwrap());
            }
        }
        text
    }

    /// Every name in the data and config directories, all of which `hn-code-gui --clear` must know.
    pub(crate) fn known_entries(&self) -> Vec<String> {
        type LookUp = fn(&OsStr) -> Option<KnownEntry>;
        let mut names = Vec::new();
        let known: [(PathBuf, LookUp); 2] = [
            (self.data(), process_base::master_data_entry),
            (self.config(), process_base::client_config_entry),
        ];
        for (directory, look_up) in known {
            for entry in std::fs::read_dir(directory).into_iter().flatten() {
                let name = entry.unwrap().file_name();
                assert!(look_up(&name).is_some(), "unknown to --clear: {name:?}");
                names.push(name.into_string().unwrap());
            }
        }
        names
    }

    /// `hn-code-master args…` with this data directory, killed at the bound.
    pub(crate) async fn master(&self, args: &[&str]) -> Run {
        let mut command = tokio::process::Command::new(MASTER_EXE);
        self.master_env(&mut command);
        command.args(args);
        run(command, "").await
    }

    pub(crate) fn master_env(&self, command: &mut tokio::process::Command) {
        if self.programs().exists() {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let path = [self.programs()]
                .into_iter()
                .chain(std::env::split_paths(&path));
            command.env("PATH", std::env::join_paths(path).unwrap());
        }
        command
            .env("HN_CODE_DATA_DIR", self.data())
            .env("HN_CODE_LOG", "debug")
            .env("HN_CODE_LOG_FILE", self.master_log())
            .env_remove("HN_CODE_LISTEN")
            .env_remove("HN_CODE_ENDPOINTS")
            .env_remove("HN_CODE_MASTER_NAME");
    }

    pub(crate) fn cli_env(&self, command: &mut tokio::process::Command) {
        command
            .env("HN_CODE_CONFIG_DIR", self.config())
            .env("HN_CODE_TIMEOUT", "20")
            .env("HN_CODE_LOG", "debug")
            .env("HN_CODE_LOG_FILE", self.root.path().join("cli.log"))
            .env_remove("HN_CODE_MASTER")
            .env_remove("HN_CODE_SESSION");
    }

    /// `hn-code args…` with this config directory and `stdin`.
    pub(crate) async fn cli(&self, args: &[&str], stdin: &str) -> Run {
        let mut command = tokio::process::Command::new(cli_exe());
        self.cli_env(&mut command);
        command.args(args);
        run(command, stdin).await
    }

    /// Starts `hn-code-master` on a free loopback port and waits until its admin socket is up.
    pub(crate) async fn start_master(&self, name: &str) -> MasterProcess {
        self.start_master_on(name, "127.0.0.1:0").await
    }

    /// Starts `hn-code-master` listening on `listen`.
    pub(crate) async fn start_master_on(&self, name: &str, listen: &str) -> MasterProcess {
        self.start_exe_on(Path::new(MASTER_EXE), name, listen).await
    }

    /// Starts the master executable at `exe`, which finds its helper beside itself.
    pub(crate) async fn start_exe_on(&self, exe: &Path, name: &str, listen: &str) -> MasterProcess {
        let mut command = tokio::process::Command::new(exe);
        self.master_env(&mut command);
        let stderr =
            std::fs::File::create(self.root.path().join(format!("{name}.stderr.log"))).unwrap();
        command
            .env("HN_CODE_LISTEN", listen)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr))
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let socket = self.data().join("admin.sock");
        let deadline = Instant::now() + MASTER_BOUND;
        while !socket.exists() {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("master exited at startup: {status}; {}", self.logs());
            }
            assert!(Instant::now() < deadline, "master did not start in time");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        MasterProcess { child }
    }
}

/// A running master.
pub(crate) struct MasterProcess {
    child: Child,
}

impl MasterProcess {
    /// Kills the master without any cleanup.
    #[cfg(target_os = "linux")]
    pub(crate) async fn crash(mut self) {
        tokio::time::timeout(MASTER_BOUND, self.child.kill())
            .await
            .expect("master died in time")
            .unwrap();
    }

    /// Sends SIGTERM and waits for the exit.
    pub(crate) async fn terminate(self) -> ExitStatus {
        self.signal("-TERM").await;
        self.exited().await
    }

    pub(crate) async fn signal(&self, signal: &str) {
        let pid = self.child.id().unwrap().to_string();
        let sent = tokio::process::Command::new("kill")
            .args([signal, &pid])
            .status()
            .await
            .unwrap();
        assert!(sent.success(), "{signal} not sent");
    }

    /// Stops the process where it is until `-CONT`.
    #[cfg(target_os = "linux")]
    pub(crate) async fn pause(&self) {
        self.signal("-STOP").await;
        let tasks = format!("/proc/{}/task", self.child.id().unwrap());
        let paused = || {
            std::fs::read_dir(&tasks).unwrap().all(|task| {
                let stat = std::fs::read_to_string(task.unwrap().path().join("stat"));
                stat.is_ok_and(|stat| stat.rsplit(')').next().unwrap().starts_with(" T"))
            })
        };
        let deadline = Instant::now() + RUN_BOUND;
        while !paused() {
            assert!(Instant::now() < deadline, "master did not pause in time");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Waits for the exit.
    pub(crate) async fn exited(mut self) -> ExitStatus {
        tokio::time::timeout(MASTER_BOUND, self.child.wait())
            .await
            .expect("master stopped in time")
            .unwrap()
    }
}

pub(crate) async fn run(mut command: tokio::process::Command, stdin: &str) -> Run {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(stdin.as_bytes()).await.unwrap();
    drop(input);
    let output = tokio::time::timeout(RUN_BOUND, child.wait_with_output())
        .await
        .unwrap_or_else(|_| panic!("{command:?} finished in time"))
        .unwrap();
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

/// Upper bound of the build that keeps the sibling binaries fresh.
const CLI_BUILD_BOUND: Duration = Duration::from_secs(600);

/// The `hn-code` binary of the same build.
pub(crate) fn cli_exe() -> PathBuf {
    sibling("hn-code")
}

/// The script helper of the same build.
pub(crate) fn helper_exe() -> PathBuf {
    sibling("hn-code-script-host")
}

/// A binary beside `hn-code-master`, rebuilt once per test process so it is never stale.
fn sibling(name: &str) -> PathBuf {
    static BUILT: OnceLock<()> = OnceLock::new();
    BUILT.get_or_init(build_siblings);
    let exe =
        Path::new(MASTER_EXE).with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(exe.exists(), "binary missing at {}", exe.display());
    exe
}

/// Builds the CLI and the helper into the profile directory of `hn-code-master`; a no-op when fresh.
fn build_siblings() {
    let master = Path::new(MASTER_EXE);
    let profile_dir = master.parent().expect("profile directory");
    let target_dir = profile_dir.parent().expect("target directory");
    let profile = match profile_dir.file_name().and_then(|name| name.to_str()) {
        Some("debug") => "dev",
        Some(other) => other,
        None => panic!("profile directory has no name"),
    };
    let mut child = std::process::Command::new(env!("CARGO"))
        .args([
            "build",
            "--quiet",
            "-p",
            "hn-code-cli",
            "-p",
            "hn-code-script-host",
            "--profile",
            profile,
        ])
        .arg("--target-dir")
        .arg(target_dir)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + CLI_BUILD_BOUND;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("sibling binaries were not built in time");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(status.success(), "sibling binaries were not built");
}

/// A git-shaped repository the master accepts as a project.
pub(crate) fn repo(dirs: &Dirs) -> PathBuf {
    let repo = dirs.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git").join("HEAD"), "ref: refs/heads/trunk\n").unwrap();
    repo
}

/// A loopback address whose port was free a moment ago.
pub(crate) fn free_address() -> String {
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    probe.local_addr().unwrap().to_string()
}
