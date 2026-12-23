//! A project folder, an environment directory and a running reaper.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use hn_code_env_nix::{
    CapturedEnvironment, Control, Error, InputSet, NixEnvironments, NixEnvironmentsConfig,
    ShellRequest, SourceSnapshot, VariableAllowlist, re_exports::CancellationToken,
};
use process_tree_base::TreeReaper;
use tempfile::TempDir;
use tokio::task::JoinHandle;

/// Longest one operation of a test may take.
pub const BOUND: Duration = Duration::from_secs(60);

pub struct World {
    pub dir: TempDir,
    pub nix: Option<PathBuf>,
    pub reaper: TreeReaper,
    worker: JoinHandle<()>,
}

impl World {
    pub fn new(nix: Option<PathBuf>) -> Self {
        let (reaper, worker) = TreeReaper::new();
        let world = Self {
            dir: tempfile::tempdir().unwrap(),
            nix,
            reaper,
            worker: tokio::spawn(worker.run(std::future::pending())),
        };
        fs::create_dir(world.root()).unwrap();
        world.git(&["init", "-q", "-b", "main", "."]);
        world
    }

    /// A world whose Nix is a shell script.
    pub fn with_script(body: &str) -> Self {
        let mut world = Self::new(None);
        let (text, program) = (world.dir.path().join("text"), world.dir.path().join("nix"));
        let version = "case \"$*\" in *--version) echo 'nix (Nix) 2.34.6'; exit;; esac";
        fs::write(&text, format!("#!/bin/sh\n{version}\n{body}\n")).unwrap();
        // Copied by a child: a file this process wrote may still be open in a fork.
        let status = Command::new("install")
            .args(["-m", "755"])
            .args([&text, &program])
            .status();
        assert!(status.unwrap().success());
        world.nix = Some(program);
        world
    }

    pub fn root(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    pub fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn git(&self, arguments: &[&str]) {
        let output = Command::new("git")
            .current_dir(self.root())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.org"])
            .args(["-c", "protocol.file.allow=always"])
            .args(arguments)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    pub fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", "change"]);
    }

    pub fn kept(&self) -> Vec<PathBuf> {
        let kept = fs::read_dir(self.dir.path().join("environments/kept")).unwrap();
        kept.map(|entry| entry.unwrap().path()).collect()
    }

    pub async fn open(&self) -> NixEnvironments {
        NixEnvironments::open(NixEnvironmentsConfig {
            nix: self.nix.clone(),
            git: "git".into(),
            directory: self.dir.path().join("environments"),
            reaper: self.reaper.clone(),
        })
        .await
        .unwrap()
    }

    pub fn request(&self, inputs: &[&str]) -> ShellRequest {
        self.request_with(inputs, VariableAllowlist::default())
    }

    pub fn request_with(&self, inputs: &[&str], variables: VariableAllowlist) -> ShellRequest {
        let inputs = InputSet::new(inputs.iter().map(|path| (*path).to_owned())).unwrap();
        ShellRequest::new(self.root(), "default", inputs, variables).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

pub fn control() -> Control {
    Control::new(CancellationToken::new(), Instant::now() + BOUND)
}

pub async fn inspect(
    environments: &NixEnvironments,
    request: &ShellRequest,
) -> Result<Arc<SourceSnapshot>, Error> {
    environments
        .inspect(request, &control())
        .await
        .map(Arc::new)
}

/// Inspects and captures, as after an approval.
pub async fn capture(
    environments: &NixEnvironments,
    request: &ShellRequest,
) -> Result<Arc<CapturedEnvironment>, Error> {
    let snapshot = inspect(environments, request).await?;
    environments.capture(request, snapshot, &control()).await
}

/// Waits until `done` holds.
pub async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + BOUND;
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Whether the process whose id is in `file` runs.
pub fn runs(file: &Path) -> bool {
    let id = fs::read_to_string(file).unwrap();
    // A zombie has no command line.
    fs::read(format!("/proc/{}/cmdline", id.trim())).is_ok_and(|line| !line.is_empty())
}
