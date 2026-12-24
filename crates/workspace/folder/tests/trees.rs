//! Complete tree listings and whole reads of a `LocalWorkspaceHandle`.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions and fixtures"
)]

use hn_code_folder::re_exports::CancellationToken;
use hn_code_folder::{
    Error, ErrorKind, FileLimits, FileStamp, Links, LocalWorkspaceHandle, OperationControl, Tree,
    TreeLimits, WorkspaceHandle, WorkspacePath,
};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "hn-code-trees-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(base.join("root")).expect("root");
        fs::create_dir_all(base.join("outside/deep")).expect("outside");
        Self { base }
    }

    fn root(&self) -> PathBuf {
        self.base.join("root")
    }

    fn file(&self, name: &str) {
        let file = self.root().join(name);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, name).expect("file");
    }

    fn handle(&self) -> LocalWorkspaceHandle {
        LocalWorkspaceHandle::open(&self.root(), FileLimits::DEFAULT).expect("open")
    }

    fn tree(&self, start: &str, limits: TreeLimits) -> Result<Tree, Error> {
        self.handle().tree(&path(start), limits, &control())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.base);
    }
}

fn path(value: &str) -> WorkspacePath {
    WorkspacePath::new(value).expect("path")
}

fn control() -> OperationControl {
    OperationControl::with_timeout(Duration::from_secs(60), CancellationToken::new())
        .expect("control")
}

/// `folder: entry entry` lines; `@` marks a link, `/` a folder.
fn shown(tree: &Tree) -> Vec<String> {
    let folders = tree.folders.iter().map(|folder| {
        let entries = folder.entries.iter().map(|entry| {
            let link = if entry.is_link { "@" } else { "" };
            let kind = match entry.kind {
                hn_code_folder::EntryKind::Directory => "/",
                hn_code_folder::EntryKind::Symlink => "?",
                _ => "",
            };
            format!("{}{link}{kind}", entry.name.to_string_lossy())
        });
        let entries: Vec<String> = entries.collect();
        format!("{}: {}", folder.path.display(), entries.join(" "))
    });
    folders.collect()
}

#[test]
fn ignored_files_are_listed_and_git_and_hidden_data_are_not() {
    let fixture = Fixture::new();
    fixture.file(".gitignore");
    fs::write(fixture.root().join(".gitignore"), "target\n").expect("rules");
    for name in [
        "target/out",
        ".git/config",
        "sub/.git/config",
        "data/key",
        "b",
    ] {
        fixture.file(name);
    }
    let handle = fixture.handle().hiding(&fixture.root().join("data"));
    let tree = handle.tree(&path(""), TreeLimits::new(100), &control());
    assert_eq!(
        shown(&tree.expect("tree")),
        [": .gitignore b sub/ target/", "sub: ", "target: out"]
    );
    let hidden = handle.tree(&path("data"), TreeLimits::new(100), &control());
    assert_eq!(hidden.expect_err("hidden").kind(), ErrorKind::PathEscape);
}

#[test]
fn a_tree_is_whole_or_an_error() {
    let fixture = Fixture::new();
    for name in ["a/1", "a/2", "b"] {
        fixture.file(name);
    }
    let whole = fixture.tree("", TreeLimits::new(4)).expect("at the limit");
    assert_eq!(shown(&whole), [": a/ b", "a: 1 2"]);
    let more = fixture.tree("", TreeLimits::new(3)).expect_err("one more");
    assert_eq!(more.kind(), ErrorKind::TooLarge { limit: 3 });
    let top = TreeLimits::new(2).with_max_depth(Some(1));
    assert_eq!(shown(&fixture.tree("", top).expect("top")), [": a/ b"]);
    let handle = fixture.handle();
    let late = OperationControl::new(Instant::now(), CancellationToken::new());
    let late = handle.tree(&path(""), TreeLimits::new(9), &late);
    assert_eq!(late.expect_err("late").kind(), ErrorKind::Timeout);
    let token = CancellationToken::new();
    token.cancel();
    let stopped = OperationControl::with_timeout(Duration::from_secs(9), token).expect("control");
    let stopped = handle.tree(&path(""), TreeLimits::new(9), &stopped);
    assert_eq!(stopped.expect_err("stopped").kind(), ErrorKind::Cancelled);
    let file = fixture.tree("b", TreeLimits::new(9)).expect_err("a file");
    assert_eq!(file.kind(), ErrorKind::NotDirectory);
}

#[test]
fn links_are_entered_only_when_asked_and_never_in_circles_or_out() {
    let fixture = Fixture::new();
    fixture.file("a/one");
    fixture.file("b/two");
    let root = fixture.root();
    symlink("../b", root.join("a/to-b")).expect("link");
    symlink("../a", root.join("b/to-a")).expect("link");
    symlink("..", root.join("a/up")).expect("link");
    symlink(fixture.base.join("outside"), root.join("out")).expect("link");
    symlink("nowhere", root.join("lost")).expect("link");
    let kept = fixture.tree("", TreeLimits::new(100)).expect("kept");
    let top = ": a/ b/ lost@? out@?";
    assert_eq!(shown(&kept), [top, "a: one to-b@/ up@/", "b: to-a@/ two"]);
    let limits = TreeLimits::new(100).with_links(Links::Follow);
    let followed = fixture.tree("", limits).expect("followed");
    assert_eq!(
        shown(&followed),
        [
            top,
            "a: one to-b@/ up@/",
            "a/to-b: to-a@/ two",
            "b: to-a@/ two",
            "b/to-a: one to-b@/ up@/",
        ]
    );
}

#[test]
fn a_closed_folder_below_is_an_entry_and_the_start_an_error() {
    let fixture = Fixture::new();
    fixture.file("closed/x");
    let closed = fixture.root().join("closed");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).expect("close");
    // Root reads it anyway.
    let readable = fs::read_dir(&closed).is_ok();
    let below = fixture.tree("", TreeLimits::new(9));
    let start = fixture.tree("closed", TreeLimits::new(9));
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).expect("open");
    if !readable {
        assert_eq!(shown(&below.expect("below")), [": closed/"]);
        assert_eq!(start.expect_err("start").kind(), ErrorKind::Io);
    }
}

#[test]
fn a_whole_read_has_its_own_limit_and_the_files_stamp() {
    let fixture = Fixture::new();
    fixture.file("a");
    let file = fixture.root().join("a");
    fs::write(&file, "12345").expect("write");
    let limits = FileLimits::new(2, 9).expect("limits");
    let handle = LocalWorkspaceHandle::open(&fixture.root(), limits).expect("open");
    let read = handle.read_whole(&path("a"), 5).expect("at the limit");
    assert_eq!(read.bytes(), b"12345");
    let stamp = || FileStamp::from(&fs::metadata(&file).expect("metadata"));
    assert_eq!(*read.stamp(), stamp());
    let more = handle.read_whole(&path("a"), 4).expect_err("too large");
    assert_eq!(more.kind(), ErrorKind::TooLarge { limit: 4 });
    let written = handle.write(&path("a"), b"new").expect("write");
    assert_eq!(written, stamp());
}

/// Measures a listing at the entry limit; run by hand with `--ignored --nocapture`.
#[test]
#[ignore = "creates 250,000 files"]
fn a_tree_of_a_quarter_million_entries() {
    let fixture = Fixture::new();
    let root = fixture.root();
    for folder in 0..500 {
        let parent = root.join(format!("package-{}/src-{folder}", folder % 20));
        fs::create_dir_all(&parent).expect("folder");
        for file in 0..498 {
            fs::write(parent.join(format!("module_{file}.rs")), "").expect("file");
        }
    }
    let resident = || {
        let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
        let line = status.lines().find(|line| line.starts_with("VmRSS"));
        line.unwrap_or_default().to_owned()
    };
    let handle = fixture.handle();
    let before = resident();
    let start = Instant::now();
    let tree = handle
        .tree(&path(""), TreeLimits::new(250_000), &control())
        .expect("tree");
    let took = start.elapsed();
    let entries: usize = tree.folders.iter().map(|folder| folder.entries.len()).sum();
    println!(
        "{entries} entries in {took:?}; {before} before, {} after",
        resident()
    );
}
