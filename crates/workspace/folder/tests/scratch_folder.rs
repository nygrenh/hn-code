//! `ScratchFolder` life, confinement and changes through the public API.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions and fixtures"
)]

use hn_code_folder::re_exports::CancellationToken;
use hn_code_folder::{
    ErrorKind, Links, OperationControl, ScratchFolder, ScratchPath, TreeLimits, free_bytes,
};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// `session/scratch` next to `project/`, removed on drop.
struct Fixture {
    base: PathBuf,
    scratch: ScratchFolder,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "hn-code-scratch-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(base.join("session")).expect("session");
        fs::create_dir_all(base.join("project")).expect("project");
        fs::write(base.join("project/a.txt"), "project").expect("file");
        let scratch = ScratchFolder::new(base.join("session/scratch"));
        Self { base, scratch }
    }

    fn project_file(&self) -> PathBuf {
        self.base.join("project/a.txt")
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.scratch.path().join(name)).expect("text")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.base);
    }
}

fn path(value: &str) -> ScratchPath {
    ScratchPath::new(value).expect("scratch path")
}

fn control() -> OperationControl {
    OperationControl::with_timeout(Duration::from_secs(30), CancellationToken::new())
        .expect("control")
}

fn kind(result: Result<impl std::fmt::Debug, hn_code_folder::Error>) -> ErrorKind {
    result.expect_err("must be refused").kind()
}

#[test]
fn it_is_private_created_on_first_use_and_again_when_missing() {
    let fixture = Fixture::new();
    let root = fixture.scratch.path();
    assert!(!root.exists());
    for _ in 0..2 {
        fixture.scratch.write(&path("a"), b"x").expect("write");
        let mode = fs::metadata(root).expect("metadata").permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        fs::remove_dir_all(root).expect("remove");
    }
    fs::remove_dir_all(fixture.base.join("session")).expect("remove");
    assert_eq!(kind(fixture.scratch.create()), ErrorKind::NotFound);
    assert!(!fixture.base.join("session").exists(), "a session is gone");
}

#[test]
fn a_link_in_place_of_the_folder_is_refused() {
    let fixture = Fixture::new();
    symlink(fixture.base.join("project"), fixture.scratch.path()).expect("link");
    assert_eq!(
        kind(fixture.scratch.write(&path("a.txt"), b"x")),
        ErrorKind::Io
    );
    assert_eq!(
        fs::read_to_string(fixture.project_file()).expect("text"),
        "project"
    );
}

#[test]
fn links_and_hard_links_out_of_it_change_and_reveal_nothing() {
    let fixture = Fixture::new();
    let scratch = &fixture.scratch;
    scratch.create().expect("create");
    symlink(fixture.project_file(), scratch.path().join("file")).expect("link");
    symlink(fixture.base.join("project"), scratch.path().join("dir")).expect("link");
    symlink("/nowhere/x", scratch.path().join("dangling")).expect("link");
    fs::hard_link(fixture.project_file(), scratch.path().join("hard")).expect("hard link");
    for name in ["file", "dir/a.txt", "dir/new", "dangling"] {
        let name = path(name);
        assert_eq!(kind(scratch.write(&name, b"x")), ErrorKind::PathEscape);
        assert_eq!(kind(scratch.append(&name, b"x")), ErrorKind::PathEscape);
        assert_eq!(
            kind(scratch.write_at(&name, 0, b"x")),
            ErrorKind::PathEscape
        );
        assert_eq!(kind(scratch.read_whole(&name, 100)), ErrorKind::PathEscape);
        assert_eq!(kind(scratch.real_path(&name)), ErrorKind::PathEscape);
    }
    assert_eq!(
        kind(scratch.remove_file(&path("dir/a.txt"))),
        ErrorKind::PathEscape
    );
    assert_eq!(
        kind(scratch.rename(&path("hard"), &path("dir/b"))),
        ErrorKind::PathEscape
    );
    assert_eq!(
        kind(scratch.make_folder(&path("dir/b"), true, true)),
        ErrorKind::PathEscape
    );
    let shared = ErrorKind::InvalidRequest { field: "path" };
    assert_eq!(kind(scratch.write(&path("hard"), b"x")), shared);
    assert_eq!(kind(scratch.append(&path("hard"), b"x")), shared);
    // The link itself lies in scratch and may go.
    scratch.remove_file(&path("file")).expect("remove link");
    assert_eq!(
        fs::read_to_string(fixture.project_file()).expect("text"),
        "project"
    );
    let entries = fs::read_dir(fixture.base.join("project")).expect("list");
    assert_eq!(entries.count(), 1);
}

#[test]
fn files_are_written_added_to_and_overwritten_in_part() {
    let fixture = Fixture::new();
    let scratch = &fixture.scratch;
    scratch.write(&path("a/b/c"), b"12345").expect("write");
    scratch.write(&path("a/b/c"), b"123").expect("shorter");
    scratch.append(&path("a/b/c"), b"45").expect("append");
    scratch.write_at(&path("a/b/c"), 1, b"xy").expect("in part");
    assert_eq!(fixture.text("a/b/c"), "1xy45");
    scratch.append(&path("new"), b"n").expect("append creates");
    assert_eq!(
        kind(scratch.write_at(&path("no"), 0, b"x")),
        ErrorKind::NotFound
    );
    assert_eq!(
        kind(scratch.write(&path("a"), b"x")),
        ErrorKind::IsDirectory
    );
    assert_eq!(kind(scratch.write(&path(""), b"x")), ErrorKind::IsDirectory);
    let limit = ErrorKind::TooLarge { limit: 4 };
    assert_eq!(kind(scratch.read_whole(&path("a/b/c"), 4)), limit);
    let read = scratch.read_whole(&path("a/b/c"), 5).expect("at the limit");
    assert_eq!(read.bytes(), b"1xy45");
    assert_eq!(scratch.size(&control()).expect("size"), 6);
}

#[test]
fn folders_are_made_moved_and_removed_as_in_python() {
    let fixture = Fixture::new();
    let scratch = &fixture.scratch;
    let make = |name, parents, exist_ok| scratch.make_folder(&path(name), parents, exist_ok);
    assert_eq!(kind(make("a/b", false, false)), ErrorKind::NotFound);
    make("a/b", true, false).expect("parents");
    assert_eq!(kind(make("a/b", true, false)), ErrorKind::Exists);
    make("a/b", false, true).expect("exist_ok");
    scratch.write(&path("a/f"), b"1").expect("write");
    assert_eq!(kind(make("a/f", false, true)), ErrorKind::Exists);
    assert_eq!(kind(scratch.remove_folder(&path("a"))), ErrorKind::Io);
    assert_eq!(
        kind(scratch.remove_folder(&path("a/f"))),
        ErrorKind::NotDirectory
    );
    assert_eq!(
        kind(scratch.remove_file(&path("a/b"))),
        ErrorKind::IsDirectory
    );
    assert_eq!(kind(scratch.remove_file(&path("no"))), ErrorKind::NotFound);
    scratch.write(&path("g"), b"2").expect("write");
    scratch
        .rename(&path("a/f"), &path("g"))
        .expect("replaces a file");
    assert_eq!(fixture.text("g"), "1");
    scratch.rename(&path("a"), &path("c")).expect("a folder");
    scratch.remove_folder(&path("c/b")).expect("empty");
    let root = ErrorKind::InvalidRequest { field: "path" };
    assert_eq!(kind(scratch.remove_folder(&path("."))), root);
    assert_eq!(kind(scratch.rename(&path("."), &path("x"))), root);
}

#[test]
fn it_holds_git_repositories_and_is_located_by_absolute_paths() {
    let fixture = Fixture::new();
    let scratch = &fixture.scratch;
    scratch
        .write(&path("clone/.git/config"), b"x")
        .expect("write");
    let tree = scratch
        .tree(&path("."), TreeLimits::new(10), &control())
        .expect("tree");
    let folders: Vec<_> = tree.folders.iter().map(|folder| &folder.path).collect();
    assert_eq!(
        folders,
        ["", "clone", "clone/.git"].map(PathBuf::from).each_ref()
    );
    let found = scratch.locate(&scratch.path().join("clone/x"));
    assert_eq!(found.expect("inside"), path("clone/x"));
    assert_eq!(
        kind(scratch.locate(&fixture.project_file())),
        ErrorKind::PathEscape
    );
    symlink("clone", scratch.path().join("link")).expect("link");
    let real = scratch.real_path(&path("link/.git/new")).expect("real");
    assert_eq!(real, path("clone/.git/new"));
    let kept = scratch.metadata(&path("link"), Links::Keep).expect("link");
    assert!(kept.is_symlink());
    let followed = scratch.metadata(&path("link"), Links::Follow);
    assert!(followed.expect("target").is_dir());
    let free = free_bytes(scratch.path()).expect("free");
    assert!(free.is_some_and(|free| free > 0));
}
