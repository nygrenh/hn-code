//! The kept project environments of a master.
use crate::prelude::*;

use std::{
    process::Command,
    time::{Duration, Instant},
};

use exec::{EnvironmentControl, EnvironmentProblem, EnvironmentSpec, EnvironmentStore};

use crate::compose::{self, Reaper};

const BOUND: Duration = Duration::from_secs(20);

const LOCK: &str = r#"{"nodes":{"root":{}},"root":"root","version":7}"#;

fn git(directory: &std::path::Path, args: &[&str]) {
    let done = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(directory)
        .status()
        .expect("git runs");
    assert!(done.success(), "git {args:?}");
}

#[tokio::test]
async fn a_master_without_nix_starts_and_refuses_only_captures() {
    let root = tempfile::tempdir().expect("directory");
    let folder = root.path().join("project");
    std::fs::create_dir(&folder).expect("folder");
    std::fs::write(folder.join("flake.nix"), "{ outputs = _: { }; }\n").expect("flake");
    std::fs::write(folder.join("flake.lock"), LOCK).expect("lock file");
    git(&folder, &["init", "-q"]);
    git(&folder, &["add", "."]);
    git(&folder, &["commit", "-q", "-m", "init"]);
    let reaper = Reaper::start().expect("reaper");
    let store: Box<dyn EnvironmentStore> = Box::new(
        compose::environments(root.path(), None, reaper.handle())
            .await
            .expect("opens without nix"),
    );
    let spec = EnvironmentSpec {
        root: folder,
        shell: "default".to_owned(),
        inputs: Vec::new(),
    };
    let control = || EnvironmentControl {
        cancellation: Default::default(),
        deadline: Instant::now() + BOUND,
    };
    let source = store.inspect(&spec, control()).await.expect("only git");
    let refused = store
        .capture(&spec, source.identity, control())
        .await
        .expect_err("no nix");
    assert_eq!(
        refused.kind(),
        exec::ErrorKind::Environment {
            problem: EnvironmentProblem::Unavailable
        }
    );
    assert!(store.identities().is_empty());
    drop(store);
    reaper.stop().await.expect("reaper stops");
}
