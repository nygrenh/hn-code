//! Autostart against a fake master executable; loopback-free, nothing real is started.
#![expect(
    clippy::unwrap_used,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use process_base::LocalMaster;

use super::ensure_running;
use crate::connection::LocalState;

/// A script that logs each subcommand to `calls` and keeps its state in `running`.
fn fake(dir: &Path, fail_start: bool) -> LocalMaster {
    let script = dir.join("fake-master");
    let start = if fail_start {
        "echo 'port taken' >&2; exit 1"
    } else {
        "touch \"$dir/running\""
    };
    fs::write(
        &script,
        format!(
            r#"#!/bin/sh
dir="$2"
echo "$3" >> "$dir/calls"
case "$3" in
  status)
    if [ -e "$dir/running" ]; then
      printf 'state=running\npid=1\nlisten=127.0.0.1:7000\nversion=0.1.0\nlog=/l\n'
    else
      printf 'state=stopped\n'
    fi ;;
  background) {start} ;;
esac
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    LocalMaster::at(script)
}

fn calls(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn data_dir() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("data");
    fs::create_dir(&dir).unwrap();
    (temp, dir)
}

#[test]
fn a_stopped_master_is_started_once() {
    let (_temp, dir) = data_dir();
    let state = ensure_running(&fake(&dir, false), &dir).unwrap();
    assert!(matches!(state, LocalState::Running { .. }));
    assert_eq!(calls(&dir), ["status", "background", "status"]);
}

#[test]
fn a_running_master_is_left_alone() {
    let (_temp, dir) = data_dir();
    fs::write(dir.join("running"), "").unwrap();
    let state = ensure_running(&fake(&dir, false), &dir).unwrap();
    assert!(matches!(state, LocalState::Running { .. }));
    assert_eq!(calls(&dir), ["status"]);
}

#[test]
fn a_failed_start_is_an_error_not_a_hang() {
    let (_temp, dir) = data_dir();
    let error = ensure_running(&fake(&dir, true), &dir).unwrap_err();
    assert!(error.to_string().contains("local master"), "{error}");
    assert_eq!(calls(&dir), ["status", "background"]);
}

#[test]
fn stale_data_is_told_apart_from_other_start_failures() {
    let (_temp, dir) = data_dir();
    let script = dir.join("stale-master");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$3\" in status) printf 'state=stopped\\n' ;; \
             *) echo 'hn-code-master: {} (store)' >&2; exit 4 ;; esac\n",
            process_base::STALE_DATA_MESSAGE
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let error = ensure_running(&LocalMaster::at(script), &dir).unwrap_err();
    assert!(super::super::fresh::is_stale(error.as_ref()), "{error}");
    let other = ensure_running(&fake(&dir, true), &dir).unwrap_err();
    assert!(!super::super::fresh::is_stale(other.as_ref()), "{other}");
}

#[test]
fn a_missing_executable_is_an_error() {
    let (_temp, dir) = data_dir();
    let master = LocalMaster::at(dir.join("absent"));
    ensure_running(&master, &dir).unwrap_err();
}
