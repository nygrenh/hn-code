//! `ScratchFolder` life, confinement and changes through the public API.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions and fixtures"
)]

use hn_code_folder::re_exports::CancellationToken;
use hn_code_folder::{
    EntryKind, ErrorKind, Links, OperationControl, ReadWindow, ScratchFolder, ScratchListing,
    ScratchPath, TreeLimits, free_bytes,
};
use std::{
    ffi::OsString,
    fs,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{PermissionsExt, symlink},
    },
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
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

fn names(listing: &ScratchListing) -> Vec<String> {
    listing
        .entries()
        .iter()
        .map(|entry| entry.name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn reading_never_creates_the_scratch_folder() {
    let fixture = Fixture::new();
    let scratch = &fixture.scratch;
    let listed = scratch.list(&ScratchPath::root(), None, 10, &control());
    assert_eq!(listed.expect("empty"), ScratchListing::default());
    let missing = scratch.list(&path("a"), None, 10, &control());
    assert_eq!(kind(missing), ErrorKind::NotFound);
    let read = scratch.read_part(&path("a"), ReadWindow::head(1), &control());
    assert_eq!(kind(read), ErrorKind::NotFound);
    assert!(!scratch.path().exists());
}

#[test]
fn a_listing_pages_through_every_name_in_byte_order() {
    let fixture = Fixture::new();
    let root = fixture.scratch.path().join("many");
    fs::create_dir_all(&root).expect("folder");
    let mut expected: Vec<OsString> = (0..25).map(|n| format!("n{n}").into()).collect();
    expected.push(OsString::from_vec(vec![b'n', 0xFF]));
    expected.push("line\nbreak".into());
    for name in &expected {
        fs::write(root.join(name), "x").expect("file");
    }
    expected.sort();
    let (mut seen, mut after) = (Vec::<OsString>::new(), None::<Vec<u8>>);
    loop {
        let page = fixture
            .scratch
            .list(&path("many"), after.as_deref(), 10, &control())
            .expect("page");
        seen.extend(page.entries().iter().map(|entry| entry.name().to_owned()));
        let Some(last) = page.entries().last().filter(|_last| page.has_more()) else {
            break;
        };
        after = Some(last.name().as_bytes().to_vec());
    }
    assert_eq!(seen, expected);
}

#[test]
fn a_listing_tells_types_and_never_looks_outside() {
    let fixture = Fixture::new();
    let root = fixture.scratch.path().to_path_buf();
    fs::create_dir_all(root.join("d")).expect("folder");
    fs::write(root.join("d/f"), "12345").expect("file");
    symlink("d/f", root.join("inner")).expect("link");
    symlink(fixture.project_file(), root.join("out")).expect("link");
    symlink("nowhere", root.join("dangling")).expect("link");
    symlink("d", root.join("dir")).expect("link");
    let listed = fixture
        .scratch
        .list(&ScratchPath::root(), None, 10, &control())
        .expect("list");
    assert_eq!(names(&listed), ["d", "dangling", "dir", "inner", "out"]);
    let told: Vec<_> = listed
        .entries()
        .iter()
        .map(|entry| (entry.kind(), entry.is_link()))
        .collect();
    assert_eq!(
        told,
        [
            (EntryKind::Directory, false),
            (EntryKind::Symlink, true),
            (EntryKind::Directory, true),
            (EntryKind::File, true),
            (EntryKind::Symlink, true),
        ]
    );
    let inner = listed.entries().get(3).expect("inner");
    assert_eq!(inner.size(), 5);
    assert!(inner.modified().is_some());
    symlink(fixture.base.join("project"), root.join("project")).expect("link");
    for (name, wanted) in [
        ("project", ErrorKind::PathEscape),
        ("dangling", ErrorKind::PathEscape),
        ("inner", ErrorKind::NotDirectory),
        ("none", ErrorKind::NotFound),
    ] {
        let listed = fixture.scratch.list(&path(name), None, 10, &control());
        assert_eq!(kind(listed), wanted, "{name}");
    }
    let through = fixture
        .scratch
        .list(&path("dir"), None, 10, &control())
        .expect("a linked folder inside");
    assert_eq!(names(&through), ["f"]);
}

#[test]
fn parts_of_one_version_share_a_stamp_and_a_change_gives_another() {
    let fixture = Fixture::new();
    let file = fixture.scratch.path().join("f");
    fs::create_dir_all(fixture.scratch.path()).expect("folder");
    fs::write(&file, "aaaabbbb").expect("file");
    let read = |offset, len| {
        fixture
            .scratch
            .read_part(&path("f"), ReadWindow::new(offset, len), &control())
    };
    let first = read(0, 4).expect("first");
    let second = read(4, 100).expect("second");
    assert_eq!(
        (first.bytes(), second.bytes()),
        (&b"aaaa"[..], &b"bbbb"[..])
    );
    assert_eq!(first.stamp(), second.stamp());
    assert_eq!(first.file_size(), 8);
    assert_eq!(read(8, 4).expect("at the end").bytes(), b"");
    assert_eq!(read(9, 4).expect("past the end").offset(), 8);
    // The same size, written right after a read: only the stamp can tell.
    fs::write(&file, "ccccdddd").expect("change");
    let third = read(4, 4).expect("third");
    assert_eq!(third.bytes(), b"dddd");
    assert_ne!(first.stamp().to_bytes(), third.stamp().to_bytes());
    // Replaced by a copy with the old times.
    let old = fs::metadata(&file)
        .expect("metadata")
        .modified()
        .expect("time");
    let copy = fixture.base.join("session/copy");
    fs::write(&copy, "eeeeffff").expect("copy");
    fs::File::options()
        .write(true)
        .open(&copy)
        .and_then(|copy| copy.set_modified(old))
        .expect("time");
    fs::rename(&copy, &file).expect("replace");
    let fourth = read(4, 4).expect("fourth");
    assert_ne!(third.stamp().to_bytes(), fourth.stamp().to_bytes());
}

#[test]
fn a_file_replaced_after_it_was_listed_is_refused() {
    let fixture = Fixture::new();
    let file = fixture.scratch.path().join("f");
    fs::create_dir_all(fixture.scratch.path()).expect("folder");
    let read = || {
        fixture
            .scratch
            .read_part(&path("f"), ReadWindow::head(10), &control())
    };
    symlink(fixture.project_file(), &file).expect("link");
    assert_eq!(kind(read()), ErrorKind::PathEscape);
    fs::remove_file(&file).expect("remove");
    fs::create_dir(&file).expect("folder");
    assert_eq!(kind(read()), ErrorKind::IsDirectory);
    fs::remove_dir(&file).expect("remove");
    let pipe = std::process::Command::new("mkfifo").arg(&file).status();
    assert!(pipe.expect("mkfifo").success());
    assert_eq!(kind(read()), ErrorKind::InvalidRequest { field: "path" });
    fs::remove_file(&file).expect("remove");
    // The scratch folder itself replaced by a link.
    fs::remove_dir(fixture.scratch.path()).expect("remove");
    symlink(fixture.base.join("project"), fixture.scratch.path()).expect("link");
    let listed = fixture
        .scratch
        .list(&ScratchPath::root(), None, 10, &control());
    assert_eq!(kind(listed), ErrorKind::PathEscape);
    assert_eq!(kind(read()), ErrorKind::PathEscape);
}

/// Links and contents are swapped while the reader runs.
#[test]
fn no_swap_under_a_reader_shows_foreign_or_mixed_bytes() {
    let fixture = Fixture::new();
    let root = fixture.scratch.path().to_path_buf();
    fs::create_dir_all(root.join("real")).expect("folder");
    fs::write(root.join("real/a.txt"), "scratch").expect("file");
    fs::write(root.join("text"), "a".repeat(100_000)).expect("file");
    let project = fixture.base.join("project");
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut turn = 0_usize;
            while !stop.load(Ordering::Relaxed) {
                let _moved = fs::rename(root.join("real"), root.join("d"));
                let _back = fs::rename(root.join("d"), root.join("real"));
                let _link = symlink(&project, root.join("d"));
                let _gone = fs::remove_file(root.join("d"));
                turn += 1;
                if turn.is_multiple_of(500) {
                    let letter = if turn.is_multiple_of(1000) { "a" } else { "b" };
                    let _write = fs::write(root.join("text"), letter.repeat(100_000));
                }
            }
        });
        let ends = std::time::Instant::now() + Duration::from_millis(700);
        while std::time::Instant::now() < ends {
            if let Ok(read) =
                fixture
                    .scratch
                    .read_part(&path("d/a.txt"), ReadWindow::head(100), &control())
            {
                assert_eq!(read.bytes(), b"scratch");
            }
            if let Ok(read) =
                fixture
                    .scratch
                    .read_part(&path("text"), ReadWindow::head(100_000), &control())
            {
                let first = read.bytes().first();
                assert!(read.bytes().iter().all(|byte| Some(byte) == first));
            }
        }
        stop.store(true, Ordering::Relaxed);
    });
}

#[test]
fn a_cancelled_reader_stops() {
    let fixture = Fixture::new();
    fixture.scratch.create().expect("create");
    let token = CancellationToken::new();
    let control =
        OperationControl::with_timeout(Duration::from_secs(30), token.clone()).expect("control");
    token.cancel();
    let listed = fixture
        .scratch
        .list(&ScratchPath::root(), None, 10, &control);
    assert_eq!(kind(listed), ErrorKind::Cancelled);
    let read = fixture
        .scratch
        .read_part(&path("f"), ReadWindow::head(1), &control);
    assert_eq!(kind(read), ErrorKind::Cancelled);
}
