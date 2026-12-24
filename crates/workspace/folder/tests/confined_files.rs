//! `LocalWorkspaceHandle` confinement and bounds through the public API.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions and fixtures"
)]

use hn_code_folder::{
    EntryKind, ErrorKind, FileLimits, FileStamp, IgnoredFiles, LocalWorkspaceHandle, ReadWindow,
    WalkLimits, WorkspaceHandle, WorkspacePath,
};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temporary `root/` plus a sibling `outside/`, removed on drop.
struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "hn-code-confined-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(base.join("root")).expect("root");
        fs::create_dir_all(base.join("outside")).expect("outside");
        fs::write(base.join("outside/secret"), b"secret").expect("secret");
        Self { base }
    }

    fn root(&self) -> PathBuf {
        self.base.join("root")
    }

    fn outside(&self) -> PathBuf {
        self.base.join("outside")
    }

    fn handle(&self, limits: FileLimits) -> LocalWorkspaceHandle {
        LocalWorkspaceHandle::open(&self.root(), limits).expect("open handle")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.base);
    }
}

fn path(value: &str) -> WorkspacePath {
    WorkspacePath::new(value).expect("workspace path")
}

fn escape_kind(result: Result<impl std::fmt::Debug, hn_code_folder::Error>) -> ErrorKind {
    result.expect_err("must be refused").kind()
}

#[test]
fn symlink_to_outside_is_refused_for_every_operation() {
    let fixture = Fixture::new();
    symlink(
        fixture.outside().join("secret"),
        fixture.root().join("file-link"),
    )
    .expect("link");
    symlink(fixture.outside(), fixture.root().join("dir-link")).expect("link");
    let handle = fixture.handle(FileLimits::DEFAULT);
    let window = ReadWindow::head(64);
    assert_eq!(
        escape_kind(handle.read(&path("file-link"), window)),
        ErrorKind::PathEscape
    );
    assert_eq!(
        escape_kind(handle.read(&path("dir-link/secret"), window)),
        ErrorKind::PathEscape
    );
    assert_eq!(
        escape_kind(handle.write(&path("file-link"), b"x")),
        ErrorKind::PathEscape
    );
    assert_eq!(
        escape_kind(handle.write(&path("dir-link/new"), b"x")),
        ErrorKind::PathEscape
    );
    assert_eq!(
        escape_kind(handle.stat(&path("dir-link/secret"))),
        ErrorKind::PathEscape
    );
    assert_eq!(
        escape_kind(handle.walk(
            &path("dir-link"),
            WalkLimits::new(10, 4, IgnoredFiles::Skip)
        )),
        ErrorKind::PathEscape
    );
    assert_eq!(
        fs::read(fixture.outside().join("secret")).expect("secret"),
        b"secret"
    );
    assert!(!fixture.outside().join("new").exists());
    let link = handle
        .stat(&path("file-link"))
        .expect("stat")
        .expect("exists");
    assert_eq!(
        link.kind(),
        EntryKind::Symlink,
        "stat reports the link itself"
    );
}

#[test]
fn symlink_chain_is_resolved_to_its_final_target() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fs::write(root.join("real"), b"inside").expect("real");
    symlink(root.join("real"), root.join("hop2")).expect("link");
    symlink("hop2", root.join("hop1")).expect("link");
    symlink(fixture.outside().join("secret"), root.join("out2")).expect("link");
    symlink("out2", root.join("out1")).expect("link");
    let handle = fixture.handle(FileLimits::DEFAULT);
    let read = handle
        .read(&path("hop1"), ReadWindow::head(64))
        .expect("inside chain");
    assert_eq!(read.bytes(), b"inside");
    assert_eq!(
        escape_kind(handle.read(&path("out1"), ReadWindow::head(64))),
        ErrorKind::PathEscape
    );
    assert_eq!(
        escape_kind(handle.write(&path("out1"), b"x")),
        ErrorKind::PathEscape
    );
    assert_eq!(
        fs::read(fixture.outside().join("secret")).expect("secret"),
        b"secret"
    );
}

#[test]
fn dangling_symlink_is_refused_and_creates_nothing() {
    let fixture = Fixture::new();
    let target = fixture.outside().join("created-through-link");
    symlink(&target, fixture.root().join("dangling")).expect("link");
    symlink(
        fixture.root().join("missing"),
        fixture.root().join("dangling-inside"),
    )
    .expect("link");
    let handle = fixture.handle(FileLimits::DEFAULT);
    assert_eq!(
        escape_kind(handle.write(&path("dangling"), b"x")),
        ErrorKind::PathEscape
    );
    assert_eq!(
        escape_kind(handle.read(&path("dangling"), ReadWindow::head(1))),
        ErrorKind::PathEscape
    );
    assert_eq!(
        escape_kind(handle.write(&path("dangling-inside"), b"x")),
        ErrorKind::PathEscape
    );
    assert!(!target.exists());
}

#[test]
fn symlink_into_git_metadata_is_refused() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root().join(".git/hooks")).expect("git dir");
    symlink(
        fixture.root().join(".git/hooks"),
        fixture.root().join("hooks"),
    )
    .expect("link");
    let handle = fixture.handle(FileLimits::DEFAULT);
    assert_eq!(
        escape_kind(handle.write(&path("hooks/pre-commit"), b"x")),
        ErrorKind::PathEscape
    );
    assert!(!fixture.root().join(".git/hooks/pre-commit").exists());
}

#[test]
fn read_is_bounded_by_window_and_handle_limit() {
    let fixture = Fixture::new();
    fs::write(fixture.root().join("data"), b"0123456789").expect("data");
    let handle = fixture.handle(FileLimits::new(4, 4).expect("limits"));
    let read = handle
        .read(&path("data"), ReadWindow::new(2, 100))
        .expect("read");
    assert_eq!(read.bytes(), b"2345", "clamped to the handle limit");
    assert!(read.is_truncated());
    assert_eq!(read.file_size(), 10);
    let tail = handle
        .read(&path("data"), ReadWindow::new(8, 4))
        .expect("tail");
    assert_eq!(tail.bytes(), b"89");
    assert!(!tail.is_truncated());
    let past = handle
        .read(&path("data"), ReadWindow::new(50, 4))
        .expect("past end");
    assert!(past.bytes().is_empty());
    assert_eq!(
        escape_kind(handle.read(&path("missing"), ReadWindow::head(1))),
        ErrorKind::NotFound
    );
    fs::create_dir(fixture.root().join("dir")).expect("dir");
    assert_eq!(
        escape_kind(handle.read(&path("dir"), ReadWindow::head(1))),
        ErrorKind::InvalidRequest { field: "path" }
    );
}

#[test]
fn write_above_limit_is_refused_and_leaves_file_unchanged() {
    let fixture = Fixture::new();
    fs::write(fixture.root().join("file"), b"old").expect("file");
    let handle = fixture.handle(FileLimits::new(16, 4).expect("limits"));
    assert_eq!(
        escape_kind(handle.write(&path("file"), b"12345")),
        ErrorKind::TooLarge { limit: 4 }
    );
    assert_eq!(fs::read(fixture.root().join("file")).expect("file"), b"old");
    handle.write(&path("file"), b"1234").expect("at the limit");
    assert_eq!(
        fs::read(fixture.root().join("file")).expect("file"),
        b"1234"
    );
}

#[test]
fn write_creates_parents_replaces_and_keeps_permissions() {
    let fixture = Fixture::new();
    let handle = fixture.handle(FileLimits::DEFAULT);
    handle
        .write(&path("a/b/new.txt"), b"hello")
        .expect("create");
    assert_eq!(
        fs::read(fixture.root().join("a/b/new.txt")).expect("new"),
        b"hello"
    );
    let script = fixture.root().join("run.sh");
    fs::write(&script, b"old").expect("script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o750)).expect("mode");
    handle.write(&path("run.sh"), b"new").expect("replace");
    assert_eq!(fs::read(&script).expect("script"), b"new");
    let mode = fs::metadata(&script).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode, 0o750);
    let leftovers: Vec<_> = fs::read_dir(fixture.root())
        .expect("list")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "no temporary file remains");
    assert_eq!(
        escape_kind(handle.write(&WorkspacePath::root(), b"x")),
        ErrorKind::InvalidRequest { field: "path" }
    );
    assert_eq!(
        escape_kind(handle.write(&path("a"), b"x")),
        ErrorKind::InvalidRequest { field: "path" }
    );
}

#[test]
fn walk_is_bounded_skips_git_and_does_not_follow_symlinks() {
    let fixture = Fixture::new();
    let root = fixture.root();
    fs::create_dir_all(root.join("a/deep/deeper")).expect("dirs");
    fs::create_dir_all(root.join(".git")).expect("git");
    fs::write(root.join("a/one"), b"1").expect("file");
    fs::write(root.join("a/deep/deeper/two"), b"2").expect("file");
    fs::write(root.join("b"), b"b").expect("file");
    symlink(fixture.outside(), root.join("c-link")).expect("link");
    let handle = fixture.handle(FileLimits::DEFAULT);
    let all = handle
        .walk(
            &WorkspacePath::root(),
            WalkLimits::new(100, 10, IgnoredFiles::Skip),
        )
        .expect("walk");
    let names: Vec<String> = all
        .entries()
        .iter()
        .map(|entry| entry.path().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "a",
            "b",
            "c-link",
            "a/deep",
            "a/one",
            "a/deep/deeper",
            "a/deep/deeper/two"
        ]
    );
    assert!(!all.is_truncated());
    assert!(
        names
            .iter()
            .all(|name| !name.contains(".git") && !name.contains("secret"))
    );
    let shallow = handle.list(&WorkspacePath::root(), 100).expect("list");
    assert_eq!(shallow.entries().len(), 3);
    let bounded = handle
        .walk(
            &WorkspacePath::root(),
            WalkLimits::new(2, 10, IgnoredFiles::Skip),
        )
        .expect("bounded");
    assert_eq!(bounded.entries().len(), 2);
    assert!(bounded.is_truncated());
    assert_eq!(
        escape_kind(handle.walk(&path("b"), WalkLimits::new(1, 1, IgnoredFiles::Skip))),
        ErrorKind::InvalidRequest { field: "path" }
    );
}

#[test]
fn open_rejects_missing_or_non_directory_root() {
    let fixture = Fixture::new();
    let missing = LocalWorkspaceHandle::open(&fixture.base.join("nope"), FileLimits::DEFAULT);
    assert_eq!(escape_kind(missing), ErrorKind::NotFound);
    let file = fixture.outside().join("secret");
    assert_eq!(
        escape_kind(LocalWorkspaceHandle::open(&file, FileLimits::DEFAULT)),
        ErrorKind::InvalidRequest { field: "root" }
    );
    let handle = fixture.handle(FileLimits::DEFAULT);
    assert_eq!(
        handle.root(),
        fs::canonicalize(fixture.root()).expect("canonical")
    );
    assert!(Path::new(&format!("{handle:?}")).as_os_str().len() > 10);
}

#[test]
fn a_hidden_directory_is_neither_reachable_nor_listed() {
    let fixture = Fixture::new();
    let data = fixture.root().join("data");
    fs::create_dir(&data).expect("data");
    fs::write(data.join("key"), b"secret").expect("key");
    symlink(&data, fixture.root().join("link")).expect("link");
    let handle = fixture.handle(FileLimits::default()).hiding(&data);
    for name in ["data/key", "data/new", "link/key"] {
        assert_eq!(
            escape_kind(handle.write(&path(name), b"x")),
            ErrorKind::PathEscape
        );
    }
    let listing = handle
        .walk(
            &WorkspacePath::root(),
            WalkLimits::new(100, 10, IgnoredFiles::Skip),
        )
        .expect("walk");
    assert_eq!(listing.entries().len(), 1, "only the link");
}

#[test]
fn an_absolute_path_is_located_by_component_and_not_by_prefix() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root().join("src")).expect("src");
    fs::create_dir_all(fixture.base.join("root2")).expect("sibling");
    let handle = fixture.handle(FileLimits::DEFAULT);
    let root = fixture.root();
    for (given, want) in [
        (root.clone(), ""),
        (root.join("."), ""),
        (root.join("src/new/a.rs"), "src/new/a.rs"),
        (fixture.outside().join("../root/src"), "src"),
        (PathBuf::from("./src//a.rs"), "src/a.rs"),
    ] {
        let found = handle.locate(&given).expect("inside");
        assert_eq!(found, path(want), "{given:?}");
    }
    for outside in [
        fixture.base.clone(),
        fixture.base.join("root2"),
        fixture.base.join("root2/a.rs"),
        fixture.outside().join("secret"),
        PathBuf::from("/"),
        root.join("../outside/secret"),
        root.join("src/../../root2"),
        root.join(".git/config"),
        PathBuf::from("../root/src"),
    ] {
        assert_eq!(
            escape_kind(handle.locate(&outside)),
            ErrorKind::PathEscape,
            "{outside:?}"
        );
    }
}

#[test]
fn an_absolute_path_is_located_through_links_to_the_root() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root().join("src")).expect("src");
    let link = fixture.base.join("link");
    symlink(fixture.root(), &link).expect("root link");
    symlink(fixture.outside(), fixture.root().join("out")).expect("link out");
    let linked = LocalWorkspaceHandle::open(&link, FileLimits::DEFAULT).expect("open");
    for base in [&link, &fixture.root()] {
        let found = linked.locate(&base.join("src/a.rs")).expect("inside");
        assert_eq!(found, path("src/a.rs"), "{base:?}");
    }
    // The link itself is kept, and refused when it is followed.
    let out = linked.locate(&fixture.root().join("out")).expect("lexical");
    assert_eq!(out, path("out"));
    assert_eq!(
        escape_kind(linked.check_directory(&out)),
        ErrorKind::PathEscape
    );
}

#[test]
fn check_directory_accepts_only_existing_directories() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root().join("dir")).expect("dir");
    fs::write(fixture.root().join("file"), b"").expect("file");
    symlink("dir", fixture.root().join("link")).expect("link");
    let handle = fixture.handle(FileLimits::DEFAULT);
    for name in ["", "dir", "link"] {
        handle.check_directory(&path(name)).expect(name);
    }
    let kind = |name| escape_kind(handle.check_directory(&path(name)));
    assert_eq!(kind("missing"), ErrorKind::NotFound);
    assert_eq!(kind("file"), ErrorKind::InvalidRequest { field: "path" });
}

#[test]
fn a_file_stamp_changes_with_the_file() {
    let fixture = Fixture::new();
    let dir = fixture.root();
    let path = dir.join("a.txt");
    let stamp = || FileStamp::from(&fs::metadata(&path).expect("metadata"));
    fs::write(&path, "one").expect("write");
    let first = stamp();
    assert_eq!(first, stamp());
    assert_eq!(first.size(), 3);
    fs::write(&path, "three").expect("write");
    assert_ne!(first, stamp());
}

#[cfg(unix)]
#[test]
fn a_replaced_file_with_the_same_size_and_time_has_another_stamp() {
    let fixture = Fixture::new();
    let dir = fixture.root();
    let (old, new) = (dir.join("old"), dir.join("new"));
    fs::write(&old, "one").expect("write");
    fs::write(&new, "two").expect("write");
    let before = fs::metadata(&old).expect("metadata");
    let file = fs::File::options().write(true).open(&new).expect("open");
    file.set_modified(before.modified().expect("time"))
        .expect("set time");
    fs::rename(&new, &old).expect("replace");
    let after = fs::metadata(&old).expect("metadata");
    assert_eq!(
        before.modified().expect("time"),
        after.modified().expect("time")
    );
    assert_ne!(FileStamp::from(&before), FileStamp::from(&after));
}
