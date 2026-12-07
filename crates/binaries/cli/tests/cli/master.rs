//! `hn-code master start|stop|status` against the real `hn-code-master` binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use crate::common::{Env, Run};

const HN_CODE: &str = env!("CARGO_BIN_EXE_hn-code");

/// `hn-code-master` beside `hn-code`, built once per test process so it is never stale.
pub(crate) fn build_master() {
    static BUILT: OnceLock<()> = OnceLock::new();
    BUILT.get_or_init(|| {
        let hn_code = Path::new(HN_CODE);
        let profile_dir = hn_code.parent().unwrap();
        let profile = match profile_dir.file_name().and_then(|name| name.to_str()) {
            Some("debug") => "dev",
            Some(other) => other,
            None => panic!("profile directory has no name"),
        };
        let status = Command::new(env!("CARGO"))
            .args([
                "build",
                "--quiet",
                "-p",
                "hn-code-master",
                "--profile",
                profile,
            ])
            .arg("--target-dir")
            .arg(profile_dir.parent().unwrap())
            .status()
            .unwrap();
        assert!(status.success(), "hn-code-master was not built");
    });
}

/// A data directory whose master is stopped on drop, even when a test fails.
struct Data {
    env: Env,
}

impl Data {
    fn new() -> Self {
        build_master();
        Self { env: Env::new() }
    }

    fn dir(&self) -> PathBuf {
        self.env.path().join("data")
    }

    async fn hn_code(&self, args: &[&str]) -> Run {
        let dir = self.dir();
        let mut full = vec!["master"];
        full.extend_from_slice(args);
        full.extend(["--data-dir", dir.to_str().unwrap()]);
        self.env.run(&full, "").await
    }

    async fn json(&self, args: &[&str]) -> serde_json::Value {
        let dir = self.dir();
        let mut full = vec!["--json", "master"];
        full.extend_from_slice(args);
        full.extend(["--data-dir", dir.to_str().unwrap()]);
        self.env.run(&full, "").await.json()
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        let stopped = Command::new(HN_CODE)
            .args(["master", "stop", "--data-dir"])
            .arg(self.dir())
            .env("HN_CODE_CONFIG_DIR", self.env.config_dir())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        drop(stopped);
    }
}

#[tokio::test]
async fn start_status_stop_and_restart_on_the_same_port() {
    let data = Data::new();
    assert_eq!(data.json(&["status"]).await["state"], "stopped");

    let human = data.hn_code(&["status"]).await;
    assert_eq!(human.code, 0, "{human:?}");
    assert!(human.stdout.contains("not running"), "{human:?}");

    let started = data.json(&["start"]).await;
    assert_eq!(started["state"], "running");
    assert_eq!(started["started"], true);
    assert!(started.get("invite").is_none(), "{started}");
    let address = started["address"].as_str().unwrap().to_owned();
    assert!(address.starts_with("ws://127.0.0.1:"), "{address}");
    assert!(started["log"].as_str().unwrap().ends_with("master.log"));

    let status = data.json(&["status"]).await;
    assert_eq!(status["state"], "running");
    assert_eq!(status["address"], address.as_str());
    assert_eq!(status["pid"], started["pid"]);

    let again = data.hn_code(&["start"]).await;
    assert_eq!(again.code, 0, "{again:?}");
    assert!(again.stdout.contains("already running"), "{again:?}");
    assert!(again.stdout.contains(&address), "{again:?}");
    assert!(!again.stdout.contains("hn-code://"), "{again:?}");

    let invite = data.hn_code(&["start", "--invite"]).await;
    assert_eq!(invite.code, 0, "{invite:?}");
    assert!(invite.stdout.contains("hn-code://pair?"), "{invite:?}");

    assert_eq!(data.json(&["stop"]).await["state"], "stopped");
    assert_eq!(data.json(&["status"]).await["state"], "stopped");

    let restarted = data.json(&["start"]).await;
    assert_eq!(restarted["started"], true);
    assert_eq!(restarted["address"], address.as_str());
    assert_eq!(data.json(&["stop"]).await["state"], "stopped");
}

#[tokio::test]
async fn stopping_a_master_that_is_not_running_is_not_an_error() {
    let data = Data::new();
    assert_eq!(data.json(&["stop"]).await["state"], "not_running");
    let human = data.hn_code(&["stop"]).await;
    assert_eq!(human.code, 0, "{human:?}");
    assert!(human.stdout.contains("not running"), "{human:?}");
}

#[tokio::test]
async fn a_missing_hn_code_master_says_how_to_install_it() {
    let env = Env::new();
    let bare = env.path().join("bin");
    std::fs::create_dir_all(&bare).unwrap();
    let hn_code = bare.join(Path::new(HN_CODE).file_name().unwrap());
    std::fs::copy(HN_CODE, &hn_code).unwrap();
    let output = Command::new(&hn_code)
        .args(["master", "status", "--data-dir"])
        .arg(env.path().join("data"))
        .env("HN_CODE_CONFIG_DIR", env.config_dir())
        .env("PATH", &bare)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("hn-code-master not found; install it next to hn-code or on PATH"),
        "{stderr}"
    );
}
