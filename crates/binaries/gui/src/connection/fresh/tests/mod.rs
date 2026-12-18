//! Moving data aside and recognising stale-data start failures.
use crate::prelude::*;

use super::{is_stale, move_aside};

#[test]
fn the_folder_is_renamed_with_its_content_and_never_deleted() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("data");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("master.db"), b"old").unwrap();
    let aside = move_aside(&dir, 42).unwrap();
    assert_eq!(aside, root.path().join("data.old-42"));
    assert!(!dir.exists());
    assert_eq!(std::fs::read(aside.join("master.db")).unwrap(), b"old");
}

#[test]
fn a_taken_name_gets_a_number_instead_of_being_replaced() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("data");
    std::fs::create_dir(&dir).unwrap();
    std::fs::create_dir(root.path().join("data.old-7")).unwrap();
    std::fs::write(root.path().join("data.old-7").join("keep"), b"kept").unwrap();
    let aside = move_aside(&dir, 7).unwrap();
    assert_eq!(aside, root.path().join("data.old-7-1"));
    assert_eq!(
        std::fs::read(root.path().join("data.old-7").join("keep")).unwrap(),
        b"kept"
    );
}

#[test]
fn a_missing_folder_is_an_error() {
    let root = tempfile::tempdir().unwrap();
    let error = move_aside(&root.path().join("absent"), 1).unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::LocalState));
}

#[test]
fn stale_data_is_found_through_the_source_chain_only() {
    let stale = process_base::Error::new(process_base::ErrorKind::StaleData, "old");
    let other = process_base::Error::new(process_base::ErrorKind::Startup, "port taken");
    let wrap =
        |source: process_base::Error| gui_err!(LocalState, "local master startup failed", source);
    assert!(is_stale(&wrap(stale)));
    assert!(!is_stale(&wrap(other)));
}
