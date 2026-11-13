//! The file registry: round trip, persistence, corrupt files.
use crate::prelude::*;

use client_runtime::{MasterEntry, MasterKey, RegistryStore};

use crate::client::select;
use crate::registry::FileRegistry;

fn entry(byte: u8, label: &str) -> MasterEntry {
    MasterEntry::new(
        MasterKey::from_bytes([byte; 32]),
        label,
        vec![
            format!("ws://127.0.0.{byte}:7777"),
            String::from("wss://tau.example/ws"),
        ],
    )
}

#[test]
fn registry_round_trips_entries_across_instances() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("masters.json");
    let registry = FileRegistry::new(path.clone());
    assert!(
        registry.load().unwrap().is_empty(),
        "a missing file is an empty registry"
    );
    let home = entry(1, "home");
    let work = entry(2, "work").with_auto_connect(false);
    registry.save(&home).unwrap();
    registry.save(&work).unwrap();
    // Saving again replaces, never duplicates.
    registry.save(&home).unwrap();
    let reopened = FileRegistry::new(path.clone());
    assert_eq!(reopened.load().unwrap(), [work.clone(), home.clone()]);
    reopened.remove(home.id()).unwrap();
    reopened.remove(home.id()).unwrap();
    assert_eq!(FileRegistry::new(path.clone()).load().unwrap(), [work]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "registry file is private: {mode:o}");
    }
}

#[test]
fn corrupt_registry_is_a_clear_local_store_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("masters.json");
    let cases = [
        "not json",
        r#"{"format":"tau-cli-registry-0","masters":[]}"#,
        r#"{"format":"tau-cli-registry-1"}"#,
        r#"{"format":"tau-cli-registry-1","masters":[{"key":"zz","label":"x","endpoints":[],"auto_connect":true}]}"#,
        r#"{"format":"tau-cli-registry-1","masters":[{"key":"0101010101010101010101010101010101010101010101010101010101010101","label":"x","auto_connect":true}]}"#,
    ];
    for contents in cases {
        std::fs::write(&path, contents).unwrap();
        let registry = FileRegistry::new(path.clone());
        let error = registry.entries().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LocalStore, "{contents}");
        assert!(error.message().contains("corrupt"), "{}", error.message());
        assert!(
            error.message().contains("masters.json"),
            "{}",
            error.message()
        );
        let runtime = registry.load().unwrap_err();
        assert_eq!(runtime.kind(), client_runtime::ErrorKind::LocalStore);
        // A corrupt file is never overwritten by a save.
        assert!(registry.save(&entry(1, "home")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
    }
}

#[test]
fn registry_updates_from_threads_do_not_lose_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("masters.json");
    let mut workers = Vec::new();
    for byte in 1..=8 {
        let path = path.clone();
        workers.push(std::thread::spawn(move || {
            FileRegistry::new(path)
                .save(&entry(byte, "worker"))
                .unwrap();
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    let entries = FileRegistry::new(path).entries().unwrap();
    assert_eq!(entries.len(), 8);
}

#[test]
fn master_selection_by_label_or_id_prefix() {
    let home = entry(1, "home");
    let work = entry(2, "work");
    let both = [home.clone(), work.clone()];
    assert_eq!(
        select(std::slice::from_ref(&home), None).unwrap(),
        home.id()
    );
    assert_eq!(select(&both, Some("work")).unwrap(), work.id());
    let prefix: String = home.id().to_string().chars().take(12).collect();
    assert_eq!(select(&both, Some(&prefix)).unwrap(), home.id());
    for (entries, wanted) in [
        (&both[..], None),
        (&[][..], None),
        (&both[..], Some("nope")),
    ] {
        assert_eq!(
            select(entries, wanted).unwrap_err().kind(),
            ErrorKind::Usage
        );
    }
}
