//! Local checks before a master is contacted, and the unreachable message.
use crate::prelude::*;

use std::fs;
use std::path::Path;

use client_runtime::re_exports::RegistryRecord;

use crate::client::unreachable_message;
use crate::commands::projects::local_repo_path;

fn record(endpoint: &str) -> RegistryRecord {
    RegistryRecord {
        master_key: [1; 32],
        label: String::from("work"),
        endpoints: vec![endpoint.to_owned()],
        credential_alias: String::from("alias"),
        device_id: client_state::re_exports::DeviceId::from_bytes([3; 32]),
        auto_connect: true,
        state: client_runtime::re_exports::MasterState::Active,
        added_at: client_runtime::re_exports::Timestamp::UNIX_EPOCH,
        last_ready_at: None,
    }
}

fn repo(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join(name).join(".git")).unwrap();
}

#[test]
fn relative_and_home_paths_resolve_to_an_absolute_repository() {
    let dir = tempfile::tempdir().unwrap();
    repo(dir.path(), "proj");
    repo(dir.path(), "home/code");
    let cwd = dir.path().canonicalize().unwrap();
    let want = cwd.join("proj");
    assert_eq!(
        local_repo_path("proj", None, &cwd).unwrap(),
        want.to_str().unwrap()
    );
    assert_eq!(
        local_repo_path("./proj/../proj", None, &cwd).unwrap(),
        want.to_str().unwrap()
    );
    let home = cwd.join("home");
    let code = home.join("code");
    assert_eq!(
        local_repo_path("~/code", Some(&home), &cwd).unwrap(),
        code.to_str().unwrap()
    );
}

#[test]
fn missing_plain_or_file_paths_are_usage_errors_with_a_human_message() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().canonicalize().unwrap();
    fs::create_dir_all(cwd.join("plain")).unwrap();
    fs::write(cwd.join("file"), b"x").unwrap();
    repo(&cwd, "top");
    fs::create_dir_all(cwd.join("top/src")).unwrap();
    for (raw, text) in [
        ("missing", "does not exist"),
        ("plain", "not a Git repository. Run `git init`"),
        ("file", "is a file, not a folder"),
        ("top/src", "top folder"),
        ("~/code", "does not exist"),
    ] {
        let error = local_repo_path(raw, None, &cwd).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Usage, "{raw}");
        assert!(error.message().contains(text), "{raw}: {}", error.message());
    }
}

#[test]
fn unreachable_text_names_the_master_and_address_and_the_fix() {
    let local = unreachable_message(Some(&record("ws://127.0.0.1:4321")), false);
    assert!(
        local.contains("\"work\"") && local.contains("ws://127.0.0.1:4321"),
        "{local}"
    );
    assert!(local.contains("hn-code master start"), "{local}");
    let remote = unreachable_message(Some(&record("wss://box.example:443")), true);
    assert!(
        remote.contains("in time") && remote.contains("box.example"),
        "{remote}"
    );
    assert!(
        remote.contains("network") && !remote.contains("hn-code master start"),
        "{remote}"
    );
    assert_eq!(
        unreachable_message(None, false),
        "the master could not be reached"
    );
}
