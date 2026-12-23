//! `--clear` over temporary directories and a fake master executable.
#![expect(
    clippy::unwrap_used,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use process_base::LocalMaster;

use super::clear;

struct Fixture {
    temp: tempfile::TempDir,
    data: PathBuf,
    config: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("share/master");
        let config = temp.path().join("config/hn-code");
        put(&data, "master.db");
        put(&data, "master.lock");
        put(&data, "sessions/one");
        put(&config, "client.db");
        put(&config, "keys/device");
        Self { temp, data, config }
    }

    /// A master whose `stop` prints `answer`, or fails when it is empty.
    fn master(&self, answer: &str) -> LocalMaster {
        let script = self.temp.path().join("fake-master");
        let body = if answer.is_empty() {
            "echo 'hn-code-master: still running (timeout)' >&2; exit 1".to_owned()
        } else {
            format!("touch \"$2/../stop-called\"; echo '{answer}'")
        };
        fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        LocalMaster::at(script)
    }

    fn run(&self, data: &Path, config: &Path, master: &LocalMaster) -> Result<Vec<String>, Error> {
        let mut said = Vec::new();
        let home = self.temp.path().join("home");
        clear(Some(data), config, Some(&home), master, &mut |line| {
            said.push(line);
        })?;
        Ok(said)
    }

    fn untouched(&self) {
        assert!(self.data.join("master.db").exists());
        assert!(self.config.join("client.db").exists());
        assert!(!old(&self.data).exists() && !old(&self.config).exists());
    }
}

fn put(dir: &Path, file: &str) {
    let path = dir.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, file).unwrap();
}

fn old(dir: &Path) -> PathBuf {
    dir.with_file_name(format!(
        "{}.old",
        dir.file_name().unwrap().to_str().unwrap()
    ))
}

#[test]
fn moves_both_directories_and_replaces_older_backups() {
    let f = Fixture::new();
    put(&old(&f.data), "master.toml");
    put(&old(&f.config), "gui-state.json");
    let said = f
        .run(&f.data, &f.config, &f.master("state=stopped"))
        .unwrap();
    assert!(!f.data.exists() && !f.config.exists());
    assert!(old(&f.data).join("sessions/one").exists());
    assert!(old(&f.config).join("keys/device").exists());
    assert!(!old(&f.data).join("master.toml").exists());
    assert!(!old(&f.config).join("gui-state.json").exists());
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(
        said.iter().any(|l| l.starts_with("stopped the master")),
        "{said:?}"
    );
}

#[test]
fn environments_and_the_script_directory_move_and_links_are_never_followed() {
    let f = Fixture::new();
    let store = f.temp.path().join("store");
    put(&store, "shell");
    fs::set_permissions(&store, fs::Permissions::from_mode(0o555)).unwrap();
    for _ in 0..2 {
        put(&f.data, "master.db");
        put(&f.data, "environments/kept/0/environment.json");
        symlink(&store, f.data.join("environments/kept/0/profile")).unwrap();
        fs::create_dir(f.data.join("script-host")).unwrap();
        // The second round removes the backup of the first.
        f.run(&f.data, &f.config, &f.master("state=stopped"))
            .unwrap();
        let link = old(&f.data).join("environments/kept/0/profile");
        assert_eq!(fs::read_link(link).unwrap(), store);
    }
    assert!(store.join("shell").exists(), "the store path stays");
    fs::set_permissions(&store, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn every_file_the_gui_saves_is_known() {
    let f = Fixture::new();
    let state = crate::config::state_path(&f.config);
    crate::persist::save(&state, &crate::persist::UiState::default()).unwrap();
    let logo = crate::config::logo_path(&f.config);
    crate::persist::save_logo(&logo, &client_logo::Memory::default()).unwrap();
    for entry in fs::read_dir(&f.config).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(super::CLIENT(&name).is_some(), "{name:?}");
    }
}

#[test]
fn missing_and_empty_directories_keep_the_backup() {
    let f = Fixture::new();
    fs::remove_dir_all(&f.data).unwrap();
    fs::remove_dir_all(&f.config).unwrap();
    fs::create_dir_all(&f.config).unwrap();
    put(&old(&f.config), "client.db");
    let said = f.run(&f.data, &f.config, &f.master("")).unwrap();
    assert!(old(&f.config).join("client.db").exists());
    assert!(!old(&f.data).exists());
    assert_eq!(said.len(), 2, "{said:?}");
}

#[test]
fn a_master_that_does_not_stop_leaves_everything() {
    let f = Fixture::new();
    put(&old(&f.data), "master.db");
    let error = f.run(&f.data, &f.config, &f.master("")).unwrap_err();
    assert!(error.to_string().contains("still running"), "{error}");
    assert!(f.data.join("master.db").exists());
    assert!(f.config.join("client.db").exists());
    assert!(old(&f.data).join("master.db").exists());
    assert!(!old(&f.config).exists());
}

#[test]
fn an_unknown_file_or_a_missing_marker_is_refused_before_the_stop() {
    let f = Fixture::new();
    let master = f.master("state=stopped");
    put(&f.config, "notes.txt");
    let error = f.run(&f.data, &f.config, &master).unwrap_err();
    assert!(error.to_string().contains("notes.txt"), "{error}");
    f.untouched();

    let logs_only = f.temp.path().join("other");
    put(&logs_only, "logs/app.log");
    f.run(&f.data, &logs_only, &master).unwrap_err();
    assert!(logs_only.exists());
    assert!(!f.data.parent().unwrap().join("stop-called").exists());
}

#[test]
fn root_home_links_and_overlaps_are_refused() {
    let f = Fixture::new();
    let master = f.master("state=stopped");
    let home = f.temp.path().join("home");
    put(&home, "client.db");
    let link = f.temp.path().join("link");
    symlink(&f.config, &link).unwrap();
    let dotted = f.config.join("../hn-code");
    let nested = f.data.join("logs");
    put(&nested, "client.db");
    for config in [
        Path::new("/"),
        &home,
        f.temp.path(),
        &link,
        &dotted,
        &nested,
    ] {
        let error = f.run(&f.data, config, &master).unwrap_err();
        assert!(
            error.to_string().contains("refusing"),
            "{config:?}: {error}"
        );
        f.untouched();
    }
}

#[test]
fn a_foreign_backup_is_never_removed() {
    let f = Fixture::new();
    put(&old(&f.config), "thesis.tex");
    f.run(&f.data, &f.config, &f.master("state=stopped"))
        .unwrap_err();
    assert!(old(&f.config).join("thesis.tex").exists());
    assert!(f.data.exists() && f.config.exists());
}

#[test]
fn an_open_client_database_is_refused() {
    let f = Fixture::new();
    put(&f.config, "client.db.lock");
    let held = fs::File::open(f.config.join("client.db.lock")).unwrap();
    held.lock_shared().unwrap();
    let error = f
        .run(&f.data, &f.config, &f.master("state=stopped"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LocalStore);
    f.untouched();
}

#[test]
fn one_shared_directory_moves_once() {
    let f = Fixture::new();
    put(&f.data, "client.db");
    f.run(&f.data, &f.data, &f.master("state=not-running"))
        .unwrap();
    assert!(old(&f.data).join("client.db").exists() && !f.data.exists());
    assert!(f.config.exists());
}
