//! Git ignore rules and the work bound of a walk through the public API.
#![cfg(unix)]
#![allow(clippy::expect_used, reason = "test assertions and fixtures")]

use hn_code_folder::{
    FileLimits, IgnoredFiles, Listing, LocalWorkspaceHandle, WalkLimits, WorkspaceHandle,
    WorkspacePath,
};
use std::{
    fs,
    os::unix::fs::symlink,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A temporary `root/` plus files beside it, removed on drop.
struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let base = std::env::temp_dir().join(format!(
            "hn-code-ignore-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let fixture = Self { base };
        fs::create_dir_all(fixture.root()).expect("root");
        for (path, contents) in files {
            fixture.write(path, contents);
        }
        fixture
    }

    fn root(&self) -> PathBuf {
        self.base.join("root")
    }

    fn write(&self, path: &str, contents: impl AsRef<[u8]>) {
        let target = self.root().join(path);
        fs::create_dir_all(target.parent().expect("parent")).expect("parent");
        fs::write(target, contents).expect("file");
    }

    fn walk(&self, start: &str, limits: WalkLimits) -> Listing {
        LocalWorkspaceHandle::open(&self.root(), FileLimits::DEFAULT)
            .expect("handle")
            .walk(&WorkspacePath::new(start).expect("path"), limits)
            .expect("walk")
    }

    /// The paths under `start` that no rule ignores.
    fn seen(&self, start: &str) -> Vec<String> {
        let listing = self.walk(start, WalkLimits::new(1000, 64, IgnoredFiles::Skip));
        assert!(!listing.is_truncated());
        paths(&listing)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.base);
    }
}

fn paths(listing: &Listing) -> Vec<String> {
    listing
        .entries()
        .iter()
        .map(|entry| entry.path().to_string())
        .collect()
}

#[test]
fn anchored_directory_only_and_plain_patterns_match_like_git() {
    let fixture = Fixture::new(&[
        (
            ".gitignore",
            "# comment\n/target\nbuild/\n*.log\ndocs/*.tmp\r\n",
        ),
        ("target/out", ""),
        ("sub/target/kept", ""),
        ("sub/build/out", ""),
        ("deep/build", "a file, not a folder"),
        ("sub/a.log", ""),
        ("docs/a.tmp", ""),
        ("docs/in/b.tmp", ""),
        (".env.example", ""),
        (".github/ci.yml", ""),
    ]);
    assert_eq!(
        fixture.seen(""),
        [
            ".env.example",
            ".github",
            ".gitignore",
            "deep",
            "docs",
            "sub",
            ".github/ci.yml",
            "deep/build",
            "docs/in",
            "docs/in/b.tmp",
            "sub/target",
            "sub/target/kept",
        ]
    );
}

#[test]
fn a_nearer_file_and_a_later_line_win_but_an_ignored_folder_stays_closed() {
    let fixture = Fixture::new(&[
        (".gitignore", "*.log\n!keep.log\nclosed/\n!closed/open\n"),
        ("keep.log", ""),
        ("drop.log", ""),
        ("closed/open", ""),
        ("closed/.gitignore", "!*\n"),
        ("sub/.gitignore", "!drop.log\nkeep.log\n/here\n"),
        ("sub/drop.log", ""),
        ("sub/keep.log", ""),
        ("sub/here", ""),
        ("sub/in/here", ""),
    ]);
    assert_eq!(
        fixture.seen(""),
        [
            ".gitignore",
            "keep.log",
            "sub",
            "sub/.gitignore",
            "sub/drop.log",
            "sub/in",
            "sub/in/here",
        ]
    );
}

#[test]
fn info_exclude_counts_less_than_a_gitignore_file() {
    let fixture = Fixture::new(&[
        (".git/info/exclude", "*.local\n"),
        ("sub/.gitignore", "!kept.local\n"),
        ("a.local", ""),
        ("sub/a.local", ""),
        ("sub/kept.local", ""),
    ]);
    assert_eq!(
        fixture.seen(""),
        ["sub", "sub/.gitignore", "sub/kept.local"]
    );
}

#[test]
fn a_walk_from_a_subfolder_keeps_the_rules_above_it() {
    let fixture = Fixture::new(&[
        (".gitignore", "/sub/out\n*.log\ntarget/\n"),
        ("sub/out", ""),
        ("sub/a.log", ""),
        ("sub/a", ""),
        ("target/a.log", ""),
        ("target/a", ""),
    ]);
    assert_eq!(fixture.seen("sub"), ["sub/a"]);
    // Naming an ignored folder lists it.
    assert_eq!(fixture.seen("target"), ["target/a"]);
}

#[test]
fn ignored_entries_do_not_use_up_the_entry_bound() {
    let fixture = Fixture::new(&[(".gitignore", "a-out/\n*.o\n"), ("src/main", "")]);
    for index in 0..50 {
        fixture.write(&format!("a-out/{index}"), "");
        fixture.write(&format!("{index}.o"), "");
    }
    let skip = fixture.walk("", WalkLimits::new(3, 8, IgnoredFiles::Skip));
    assert_eq!(paths(&skip), [".gitignore", "src", "src/main"]);
    assert!(!skip.is_truncated());
    let include = fixture.walk("", WalkLimits::new(3, 8, IgnoredFiles::Include));
    assert_eq!(include.entries().len(), 3);
    assert!(include.is_truncated());
    let all = fixture.walk("", WalkLimits::new(1000, 8, IgnoredFiles::Include));
    assert_eq!(all.entries().len(), 104);
}

#[test]
fn many_ignored_entries_end_the_walk_at_the_work_bound() {
    let fixture = Fixture::new(&[(".gitignore", "*.o\n"), ("src/main", "")]);
    for index in 0..50 {
        fixture.write(&format!("{index}.o"), "");
    }
    // The root holds 52 names and `src` one more.
    let limits = WalkLimits::new(1000, 8, IgnoredFiles::Skip);
    let cut = fixture.walk("", limits.with_max_examined(52));
    assert_eq!(paths(&cut), [".gitignore", "src"]);
    assert!(cut.is_truncated());
    assert!(
        fixture
            .walk("", limits.with_max_examined(10))
            .is_truncated()
    );
    let whole = fixture.walk("", limits.with_max_examined(53));
    assert!(!whole.is_truncated());
    assert_eq!(whole.entries().len(), 3);
}

#[test]
fn many_rules_over_many_entries_end_the_walk() {
    let fixture = Fixture::new(&[]);
    fixture.write(".gitignore", "zzz\n".repeat(32_000));
    for index in 0..3500 {
        fixture.write(&format!("{index:04}"), "");
    }
    let skip = fixture.walk("", WalkLimits::new(10_000, 8, IgnoredFiles::Skip));
    assert!(skip.is_truncated());
    assert!((1000..3500).contains(&skip.entries().len()));
    let include = fixture.walk("", WalkLimits::new(10_000, 8, IgnoredFiles::Include));
    assert!(!include.is_truncated());
}

#[test]
fn unusable_ignore_files_never_fail_the_walk() {
    let fixture = Fixture::new(&[("a.log", ""), ("big/b.log", ""), ("dir/c.log", "")]);
    // Invalid lines are passed over; the valid ones still count.
    fixture.write(".gitignore", b"{a,b\n\xff\xfe\n[z-a]\na.log\n");
    fixture.write("big/.gitignore", "*.log\n".repeat(50_000));
    fs::create_dir(fixture.root().join("dir/.gitignore")).expect("directory");
    assert_eq!(
        fixture.seen(""),
        [
            ".gitignore",
            "big",
            "dir",
            "big/.gitignore",
            "big/b.log",
            "dir/.gitignore",
            "dir/c.log",
        ]
    );
}

#[test]
fn rules_outside_the_root_are_never_read() {
    let fixture = Fixture::new(&[("a.log", ""), ("sub/b.log", "")]);
    let outside = fixture.base.join("outside");
    fs::create_dir_all(outside.join("info")).expect("outside");
    fs::write(outside.join("rules"), "*.log\n").expect("rules");
    fs::write(outside.join("info/exclude"), "*.log\n").expect("exclude");
    // The parent folder's rules, a linked ignore file and a linked `.git`.
    fs::write(fixture.base.join(".gitignore"), "*.log\n").expect("parent rules");
    symlink(outside.join("rules"), fixture.root().join("sub/.gitignore")).expect("link");
    symlink(&outside, fixture.root().join(".git")).expect("link");
    assert_eq!(
        fixture.seen(""),
        ["a.log", "sub", "sub/.gitignore", "sub/b.log"]
    );
    // An `info` link inside a real `.git` is not followed either.
    fs::remove_file(fixture.root().join(".git")).expect("unlink");
    fs::create_dir(fixture.root().join(".git")).expect("git");
    symlink(outside.join("info"), fixture.root().join(".git/info")).expect("link");
    assert_eq!(fixture.seen("").len(), 4);
}
