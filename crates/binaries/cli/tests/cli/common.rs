//! Runs the binary with a private config directory and bounded deadlines.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::fake::FakeMaster;

/// Upper bound of one CLI run.
const RUN_BOUND: Duration = Duration::from_secs(30);

/// What one run printed and how it exited.
#[derive(Debug)]
pub(crate) struct Run {
    pub(crate) code: i32,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

impl Run {
    /// The single JSON object on stdout.
    pub(crate) fn json(&self) -> Value {
        assert_eq!(self.code, 0, "{self:?}");
        serde_json::from_str(self.stdout.trim()).unwrap_or_else(|error| panic!("{error}: {self:?}"))
    }

    /// One JSON value per stdout line.
    pub(crate) fn ndjson(&self) -> Vec<Value> {
        assert_eq!(self.code, 0, "{self:?}");
        self.stdout
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

/// A private config directory, removed on drop.
pub(crate) struct Env {
    dir: TempDir,
    extra: Vec<(String, String)>,
}

impl Env {
    pub(crate) fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            extra: Vec::new(),
        }
    }

    pub(crate) fn config_dir(&self) -> PathBuf {
        self.dir.path().join("config")
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn set(&mut self, name: &str, value: &str) {
        self.extra.push((name.to_owned(), value.to_owned()));
    }

    /// Runs `hn-code args…` with `stdin`, killing it at the bound.
    pub(crate) async fn run(&self, args: &[&str], stdin: &str) -> Run {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_hn-code"));
        command
            .args(args)
            .env("HN_CODE_CONFIG_DIR", self.config_dir())
            .env("HN_CODE_TIMEOUT", "10")
            .env("HN_CODE_LOG", "warn")
            .env_remove("HN_CODE_MASTER")
            .env_remove("HN_CODE_SESSION")
            .env_remove("HN_CODE_LOG_FILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (name, value) in &self.extra {
            command.env(name, value);
        }
        let mut child = command.spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        // The child may exit without reading stdin.
        if let Err(error) = input.write_all(stdin.as_bytes()).await {
            assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe, "{error}");
        }
        drop(input);
        let output = tokio::time::timeout(RUN_BOUND, child.wait_with_output())
            .await
            .unwrap_or_else(|_| panic!("hn-code {args:?} finished in time"))
            .unwrap();
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        }
    }

    /// Runs `hn-code args…`, which must succeed, and returns its stdout as it is.
    pub(crate) async fn run_bytes(&self, args: [&str; 4]) -> Vec<u8> {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_hn-code"));
        command
            .args(args)
            .env("HN_CODE_CONFIG_DIR", self.config_dir())
            .env("HN_CODE_TIMEOUT", "10")
            .kill_on_drop(true);
        let output = tokio::time::timeout(RUN_BOUND, command.output()).await;
        let output = output.unwrap().unwrap();
        assert!(output.status.success(), "{output:?}");
        output.stdout
    }

    /// Runs `hn-code args…` and reads NDJSON lines until `done` holds for them,
    /// then kills it; panics when the bound passes first.
    pub(crate) async fn run_until(
        &self,
        args: &[&str],
        mut done: impl FnMut(&[Value]) -> bool,
    ) -> Vec<Value> {
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_hn-code"))
            .args(args)
            .env("HN_CODE_CONFIG_DIR", self.config_dir())
            .env("HN_CODE_TIMEOUT", "10")
            .env("HN_CODE_LOG", "warn")
            .env_remove("HN_CODE_MASTER")
            .env_remove("HN_CODE_SESSION")
            .env_remove("HN_CODE_LOG_FILE")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut records = Vec::new();
        let read = async {
            while !done(&records) {
                let Some(line) = lines.next_line().await.unwrap() else {
                    panic!("hn-code {args:?} ended early after {records:?}");
                };
                records.push(serde_json::from_str(&line).unwrap());
            }
        };
        tokio::time::timeout(RUN_BOUND, read)
            .await
            .unwrap_or_else(|_| panic!("hn-code {args:?} printed the records in time"));
        child.kill().await.unwrap();
        records
    }

    /// Pairs with `fake` through `masters add`, the invite on stdin.
    pub(crate) async fn pair(&self, fake: &FakeMaster) -> Run {
        self.pair_with(fake, &["--json", "masters", "add"]).await
    }

    /// Pairs with `fake` under the local `label`.
    pub(crate) async fn pair_as(&self, fake: &FakeMaster, label: &str) -> Run {
        self.pair_with(fake, &["--json", "masters", "add", "--label", label])
            .await
    }

    async fn pair_with(&self, fake: &FakeMaster, args: &[&str]) -> Run {
        let run = self.run(args, &format!("{}\n", fake.invite_uri())).await;
        assert_eq!(run.code, 0, "{run:?}");
        run
    }
}
