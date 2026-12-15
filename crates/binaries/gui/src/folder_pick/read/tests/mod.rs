#![expect(
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]
use crate::prelude::*;

use client_state::view::FolderProblem;

use super::*;

fn repo(dir: &Path, head: &str) {
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join(".git/HEAD"), head).unwrap();
}

#[test]
fn lists_folders_with_their_git_facts() {
    let root = tempfile::tempdir().unwrap();
    repo(&root.path().join("calc"), "ref: refs/heads/main\n");
    std::fs::create_dir(root.path().join("notes")).unwrap();
    std::fs::create_dir(root.path().join(".hidden")).unwrap();
    std::fs::write(root.path().join("file.txt"), "x").unwrap();
    let listing = list(root.path().to_str().unwrap()).unwrap();
    let names: Vec<_> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["calc", "notes"]);
    assert_eq!(
        listing.entries[0].repo.as_ref().unwrap().head.as_deref(),
        Some("main")
    );
    assert!(listing.entries[1].repo.is_none() && listing.repo.is_none());
}

#[test]
fn a_subfolder_points_at_its_repository() {
    let root = tempfile::tempdir().unwrap();
    repo(root.path(), "0123456789abcdef\n");
    let inner = root.path().join("src");
    std::fs::create_dir(&inner).unwrap();
    let problem = check(inner.to_str().unwrap()).unwrap_err();
    assert!(matches!(problem, FolderProblem::InsideRepository));
    let top = check(root.path().to_str().unwrap()).unwrap();
    assert_eq!(top.head.as_deref(), Some("0123456"));
}

#[test]
fn refuses_what_cannot_be_a_project() {
    let root = tempfile::tempdir().unwrap();
    let plain = root.path().to_str().unwrap();
    assert_eq!(check(plain), Err(FolderProblem::NotRepository));
    assert_eq!(check(&format!("{plain}/nope")), Err(FolderProblem::Missing));
    assert_eq!(check("rel/path"), Err(FolderProblem::Missing));
    assert_eq!(check("  "), Err(FolderProblem::Missing));
    std::fs::write(root.path().join("f"), "x").unwrap();
    assert_eq!(check(&format!("{plain}/f")), Err(FolderProblem::NotFolder));
}

#[test]
fn paths_are_absolute_or_home_relative() {
    assert!(absolute("/a/b") && absolute("~/a") && absolute("~"));
    assert!(!absolute("a/b") && !absolute("~other/a"));
    assert_eq!(basename("/home/me/repo/"), "repo");
}
