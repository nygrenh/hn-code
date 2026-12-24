//! File requests of one script against real folders and small limits.
#![cfg(unix)]
use crate::prelude::*;

use std::{
    fs,
    num::NonZeroUsize,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use agent::{
    FileAccess, FileCounts, FileData, FileError, FileErrorKind, FileForm, FileKind, FilePlace,
    FileReply, FileRequest, OperationLedger, ReadLedger, ScanRequest, ScratchChange, ScriptFiles,
    Standing, re_exports::Links,
};
use folder::{FileLimits, ScratchPath};
use runtime_base::{BlockingPool, BlockingPoolLimits, CancellationToken};
use session::re_exports::ToolCallId;
use tempfile::TempDir;

use super::{ScriptFileAccess, ScriptFileLimits, SessionFiles};
use crate::project_folder::LazyHandle;

struct World {
    dir: TempDir,
    limits: ScriptFileLimits,
    access: FileAccess,
    pool: BlockingPool,
    operations: OperationLedger,
}

impl World {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        for folder in [
            "project",
            "data/sessions/own",
            "data/sessions/other/scratch",
        ] {
            fs::create_dir_all(dir.path().join(folder)).expect("folder");
        }
        fs::write(dir.path().join("data/sessions/own/session.db"), "db").expect("database");
        fs::write(dir.path().join("data/sessions/other/scratch/x"), "x").expect("other");
        Self {
            dir,
            limits: ScriptFileLimits {
                read_bytes: 64,
                list_entries: 6,
                scratch_bytes: 100,
                free_bytes: 1,
                ..ScriptFileLimits::default()
            },
            access: FileAccess::ReadWrite,
            pool: BlockingPool::new(BlockingPoolLimits::DEFAULT),
            operations: OperationLedger::new(),
        }
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn scratch(&self) -> PathBuf {
        self.dir.path().join("data/sessions/own/scratch")
    }

    fn file(&self, name: &str, text: impl AsRef<[u8]>) {
        let file = self.project().join(name);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, text).expect("file");
    }

    fn open(&self) -> SessionFiles {
        let data = self.dir.path().join("data");
        let project = LazyHandle::new(self.project(), FileLimits::DEFAULT, data);
        ScriptFileAccess::new(
            Arc::new(project),
            &self.scratch(),
            self.access,
            self.limits,
            self.pool.clone(),
        )
        .open(
            ToolCallId::from_bytes([1; 16]),
            Box::new(self.operations.clone()),
            super::SeenFiles::default(),
        )
    }
}

async fn ask(files: &SessionFiles, request: FileRequest) -> Result<FileReply, FileError> {
    files.call(request, CancellationToken::new()).await
}

async fn read(files: &SessionFiles, path: &str) -> Result<FileReply, FileError> {
    let place = files.locate(path)?;
    let form = FileForm::Text;
    ask(files, FileRequest::Read { place, form }).await
}

async fn list(files: &SessionFiles, path: &str) -> Result<Vec<String>, FileError> {
    let place = files.locate(path)?;
    match ask(files, FileRequest::List { place }).await? {
        FileReply::Names(names) => Ok(names),
        reply => panic!("{reply:?}"),
    }
}

async fn write(files: &SessionFiles, path: &str, size: usize) -> Result<FileReply, FileError> {
    let path = scratch(path);
    let data = FileData::Text("x".repeat(size));
    change(files, ScratchChange::Write { path, data }).await
}

async fn change(files: &SessionFiles, change: ScratchChange) -> Result<FileReply, FileError> {
    ask(files, FileRequest::Change(change)).await
}

fn scratch(path: &str) -> ScratchPath {
    ScratchPath::new(path).expect("scratch path")
}

fn text(result: Result<FileReply, FileError>) -> String {
    match result.expect("text") {
        FileReply::Text(text) => text,
        reply => panic!("{reply:?}"),
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, FileError>) -> (FileErrorKind, String) {
    let error = result.expect_err("must be refused");
    (error.kind(), error.text().to_owned())
}

#[tokio::test]
async fn a_path_is_placed_lexically_from_the_project() {
    let world = World::new();
    let files = world.open();
    let (project, own) = (
        world.project().display().to_string(),
        world.scratch().display().to_string(),
    );
    let at_project = |path: &str| {
        let path = folder::WorkspacePath::new(path).expect("path");
        FilePlace::Project(path)
    };
    for (given, want) in [
        ("a/b", at_project("a/b")),
        ("", at_project("")),
        ("./a//../b/", at_project("b")),
        (&format!("{project}/a"), at_project("a")),
        ("../project/a", at_project("a")),
        (&own, FilePlace::Scratch(scratch(""))),
        (&format!("{own}/a/../b"), FilePlace::Scratch(scratch("b"))),
        (
            &format!("{own}/.git/x"),
            FilePlace::Scratch(scratch(".git/x")),
        ),
        (
            "../data/sessions/own/scratch/c",
            FilePlace::Scratch(scratch("c")),
        ),
    ] {
        assert_eq!(files.locate(given).expect(given), want, "{given}");
    }
    for outside in [
        "..".to_owned(),
        "../x".to_owned(),
        "a/../../x".to_owned(),
        "/etc/passwd".to_owned(),
        "/".to_owned(),
        format!("{project}2/x"),
        format!("{own}/../session.db"),
        format!("{own}/../../other/scratch/x"),
        "../data/sessions/own/session.db".to_owned(),
    ] {
        let want = format!("'{outside}' is outside the project and SCRATCH.");
        let answer = refused(files.locate(&outside));
        assert_eq!(answer, (FileErrorKind::Permission, want));
    }
    assert_eq!(
        refused(files.locate(".git/config")).0,
        FileErrorKind::Permission
    );
    assert_eq!(refused(files.locate("a\0b")).0, FileErrorKind::Other);
}

#[tokio::test]
async fn reads_are_counted_and_known_to_the_ledger() {
    let world = World::new();
    world.file("sub/a.txt", "one");
    world.file("bytes", [0xff, 0]);
    world.file("full", "x".repeat(64));
    world.file("over", "x".repeat(65));
    let files = world.open();
    assert_eq!(text(read(&files, "sub/a.txt").await), "one");
    assert_eq!(text(read(&files, "full").await).len(), 64);
    let path = folder::WorkspacePath::new("sub/a.txt").expect("path");
    let one = agent::re_exports::BlobDigest::of(b"one");
    assert_eq!(files.seen().compare(&path, &one), Standing::Current);
    let place = files.locate("bytes").expect("place");
    let form = FileForm::Bytes;
    let bytes = ask(&files, FileRequest::Read { place, form }).await;
    assert_eq!(bytes.expect("bytes"), FileReply::Bytes(vec![0xff, 0]));
    for (path, kind, says) in [
        (
            "bytes",
            FileErrorKind::NotUtf8,
            "'bytes' is not UTF-8 text: byte 0xff in position 0. Use read_bytes().",
        ),
        ("no", FileErrorKind::NotFound, "'no' does not exist."),
        ("sub", FileErrorKind::IsDirectory, "'sub' is a folder."),
        (
            "over",
            FileErrorKind::TooLarge,
            "'over' is 65 bytes; the limit is 64 bytes. Use tools.read_file with a line range, \
             or tools.search.",
        ),
    ] {
        let (found, told) = refused(read(&files, path).await);
        assert_eq!(found, kind, "{path}");
        assert!(told.starts_with(says), "{told}");
    }
    let counts = FileCounts {
        files_read: 3,
        bytes_read: 3 + 64 + 2,
        ..FileCounts::default()
    };
    assert_eq!(files.counts(), counts, "failures count nothing");
    assert_eq!(world.operations.active(), 0);
}

#[tokio::test]
async fn no_link_leads_out_of_either_folder() {
    let world = World::new();
    let files = world.open();
    let own = world.scratch();
    world.file("a.txt", "project");
    write(&files, "own", 1).await.expect("write");
    symlink(&own, world.project().join("to-scratch")).expect("link");
    symlink(
        world.dir.path().join("data"),
        world.project().join("to-data"),
    )
    .expect("link");
    symlink(world.project(), own.join("to-project")).expect("link");
    symlink(own.with_file_name("session.db"), own.join("to-db")).expect("link");
    let own = own.display();
    for path in [
        "to-scratch/own".to_owned(),
        "to-data/sessions/own/session.db".to_owned(),
        format!("{own}/to-project/a.txt"),
        format!("{own}/to-db"),
    ] {
        let (kind, told) = refused(read(&files, &path).await);
        assert_eq!(kind, FileErrorKind::Permission, "{path}");
        assert!(
            told.contains("is outside the project and SCRATCH"),
            "{told}"
        );
        let place = files.locate(&path).expect("lexical");
        let resolved = ask(&files, FileRequest::Resolve { place }).await;
        assert_eq!(refused(resolved).0, FileErrorKind::Permission, "{path}");
    }
    let through = write(&files, "to-project/a.txt", 3).await;
    assert_eq!(refused(through).0, FileErrorKind::Permission);
    let kept = fs::read_to_string(world.project().join("a.txt")).expect("text");
    assert_eq!(kept, "project");
}

#[tokio::test]
async fn a_listing_is_whole_or_an_error() {
    let world = World::new();
    fs::write(world.project().join(".gitignore"), "target\n").expect("rules");
    for name in ["target/out", ".git/config", "sub/a", "sub/b"] {
        world.file(name, "");
    }
    let files = world.open();
    let names = list(&files, "").await.expect("names");
    assert_eq!(names, [".gitignore", "sub", "target"]);
    let scan = |path: &str, max_depth| {
        let place = files.locate(path).expect("place");
        let links = Links::Keep;
        FileRequest::Scan(ScanRequest {
            place,
            max_depth,
            links,
        })
    };
    let FileReply::Tree(tree) = ask(&files, scan("", None)).await.expect("at the limit") else {
        panic!("not a tree");
    };
    assert_eq!(tree.entries(), 6);
    let folders: Vec<_> = tree
        .folders
        .iter()
        .map(|folder| folder.path.as_str())
        .collect();
    assert_eq!(folders, ["", "sub", "target"]);
    let entries = tree.folders.first().map(|folder| folder.entries.as_slice());
    let kinds: Vec<_> = entries
        .into_iter()
        .flatten()
        .map(|entry| entry.kind)
        .collect();
    assert_eq!(kinds, [FileKind::File, FileKind::Folder, FileKind::Folder]);
    assert_eq!(files.counts().listings, 2);
    world.file("sub/c", "");
    let root = world.project().display().to_string();
    assert_eq!(
        refused(ask(&files, scan("", None)).await),
        (
            FileErrorKind::TooLarge,
            format!(
                "'{root}' has more than 6 entries. List a subfolder, or use tools.find_files, \
                 which skips git-ignored files."
            )
        )
    );
    ask(&files, scan("", Some(1))).await.expect("one level");
    let file = list(&files, "sub/a").await;
    assert_eq!(refused(file).0, FileErrorKind::NotDirectory);
    assert_eq!(files.counts().listings, 3);

    let mut slow = World::new();
    slow.limits.deadline = Duration::ZERO;
    let late = list(&slow.open(), "").await;
    let (_, told) = refused(late);
    assert!(
        told.contains("took longer than 0 seconds. List a subfolder"),
        "{told}"
    );
}

#[tokio::test]
async fn entries_are_described_and_paths_resolved_in_the_scripts_spelling() {
    let world = World::new();
    world.file("dir/a", "123");
    symlink("dir", world.project().join("link")).expect("link");
    let file = world.project().join("dir/a");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).expect("mode");
    let files = world.open();
    let stat = async |path: &str, links| {
        let place = files.locate(path).expect("place");
        match ask(&files, FileRequest::Stat { place, links }).await {
            Ok(FileReply::Stat(stat)) => stat,
            answer => panic!("{answer:?}"),
        }
    };
    let found = stat("link/a", Links::Keep).await;
    assert_eq!((found.kind, found.size), (FileKind::File, 3));
    assert_eq!(found.permissions, 0o640);
    assert!(found.modified_ns > 0);
    assert_eq!(stat("link", Links::Keep).await.kind, FileKind::Symlink);
    assert_eq!(stat("link", Links::Follow).await.kind, FileKind::Folder);
    let place = files.locate("link/new").expect("place");
    let resolved = ask(&files, FileRequest::Resolve { place }).await;
    let want = world.project().join("dir/new").display().to_string();
    assert_eq!(resolved.expect("path"), FileReply::Path(want));
    assert_eq!(files.counts(), FileCounts::default());
}

#[tokio::test]
async fn scratch_changes_answer_as_python_does() {
    let world = World::new();
    let files = world.open();
    let path = || scratch("d/a");
    let text = |text: &str| FileData::Text(text.to_owned());
    let data = text("é1");
    let wrote = change(&files, ScratchChange::Write { path: path(), data }).await;
    assert_eq!(wrote.expect("write"), FileReply::Written(2), "characters");
    let data = FileData::Bytes(vec![b'2', b'3']);
    change(&files, ScratchChange::Append { path: path(), data })
        .await
        .expect("append");
    let (offset, data) = (2, text("x"));
    let part = ScratchChange::WriteAt {
        path: path(),
        offset,
        data,
    };
    change(&files, part).await.expect("in part");
    let kept = fs::read_to_string(world.scratch().join("d/a")).expect("text");
    assert_eq!(kept, "éx23");
    let folder = ScratchChange::RemoveFolder { path: scratch("d") };
    let (kind, told) = refused(change(&files, folder).await);
    assert_eq!(kind, FileErrorKind::Other);
    assert!(told.ends_with("/d': directory not empty."), "{told}");
    let (from, to) = (scratch("no"), scratch("d/b"));
    let gone = refused(change(&files, ScratchChange::Rename { from, to }).await);
    assert!(gone.1.ends_with("/no' does not exist."), "{}", gone.1);
    let (from, to) = (path(), scratch("no/b"));
    let gone = refused(change(&files, ScratchChange::Rename { from, to }).await);
    assert!(gone.1.ends_with("/no/b' does not exist."), "{}", gone.1);
    let counts = files.counts();
    assert_eq!((counts.scratch_writes, counts.scratch_bytes), (3, 6));
}

#[tokio::test]
async fn read_only_access_reads_scratch_and_changes_nothing() {
    let mut world = World::new();
    fs::create_dir(world.scratch()).expect("scratch");
    fs::write(world.scratch().join("a"), "kept").expect("file");
    world.access = FileAccess::ReadOnly;
    let files = world.open();
    let own = world.scratch().join("a").display().to_string();
    assert_eq!(text(read(&files, &own).await), "kept");
    let data = || FileData::Text(String::new());
    for request in [
        ScratchChange::Write {
            path: scratch("a"),
            data: data(),
        },
        ScratchChange::Append {
            path: scratch("new"),
            data: data(),
        },
        ScratchChange::MakeFolder {
            path: scratch("d"),
            parents: true,
            exist_ok: true,
        },
        ScratchChange::RemoveFile { path: scratch("a") },
        ScratchChange::Rename {
            from: scratch("a"),
            to: scratch("b"),
        },
    ] {
        let want = "files, also those in SCRATCH, cannot be changed in \"Answer questions\" mode."
            .to_owned();
        let answer = refused(change(&files, request).await);
        assert_eq!(answer, (FileErrorKind::Permission, want));
    }
    assert_eq!(fs::read_dir(world.scratch()).expect("list").count(), 1);
}

#[tokio::test]
async fn the_quota_is_measured_again_before_it_refuses() {
    let world = World::new();
    let files = world.open();
    write(&files, "a", 60).await.expect("fits");
    write(&files, "a", 100)
        .await
        .expect("replaces, at the limit");
    let full = (
        FileErrorKind::TooLarge,
        "SCRATCH is full (100 bytes). Delete files you no longer need.".to_owned(),
    );
    assert_eq!(refused(write(&files, "b", 1).await), full);
    assert!(!world.scratch().join("b").exists());
    let data = FileData::Text("x".to_owned());
    let append = ScratchChange::Append {
        path: scratch("a"),
        data,
    };
    assert_eq!(refused(change(&files, append).await), full);
    let data = FileData::Text("x".to_owned());
    let (path, offset) = (scratch("a"), 1 << 40);
    let sparse = ScratchChange::WriteAt { path, offset, data };
    assert_eq!(refused(change(&files, sparse).await), full);
    // A command made room, which the running total does not know.
    fs::write(world.scratch().join("a"), "").expect("shrink");
    write(&files, "b", 100).await.expect("measured again");
    // Commands are not limited, and what is there may still shrink or go.
    fs::write(world.scratch().join("c"), "x".repeat(500)).expect("command");
    write(&files, "c", 400).await.expect("smaller");
    assert_eq!(refused(write(&files, "d", 1).await), full);
    let remove = ScratchChange::RemoveFile { path: scratch("c") };
    change(&files, remove).await.expect("remove");
    write(&files, "b", 99).await.expect("room again");
    write(&files, "d", 1).await.expect("measured again");
}

#[tokio::test]
async fn an_almost_full_disk_refuses_writes_but_not_reads_or_removals() {
    let mut world = World::new();
    fs::create_dir(world.scratch()).expect("scratch");
    fs::write(world.scratch().join("a"), "kept").expect("file");
    world.limits.free_bytes = u64::MAX;
    let files = world.open();
    let (kind, told) = refused(write(&files, "b", 1).await);
    assert_eq!(kind, FileErrorKind::TooLarge);
    assert!(told.contains("nothing was written to SCRATCH"), "{told}");
    let own = world.scratch().join("a").display().to_string();
    assert_eq!(text(read(&files, &own).await), "kept");
    let remove = ScratchChange::RemoveFile { path: scratch("a") };
    change(&files, remove).await.expect("remove");
}

#[tokio::test]
async fn work_stays_supervised_when_the_script_is_gone_and_ends_with_its_call() {
    let mut world = World::new();
    world.file("a", "1");
    let one = NonZeroUsize::MIN;
    world.pool = BlockingPool::new(BlockingPoolLimits::new(one, 4).expect("limits"));
    let files = world.open();
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let pool = world.pool.clone();
    let held = tokio::spawn(async move {
        pool.run("hold", move || gate.recv_timeout(Duration::from_secs(10)))
            .await
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let token = CancellationToken::new();
    let place = files.locate("a").expect("place");
    let form = FileForm::Text;
    let reading = files.call(FileRequest::Read { place, form }, token.clone());
    let stop = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(world.operations.active(), 1);
        token.cancel();
    };
    let (answer, ()) = tokio::join!(reading, stop);
    assert_eq!(refused(answer).1, "the script was stopped.");
    release.send(()).expect("release");
    held.await.expect("join").expect("held").expect("gate");
    tokio::time::timeout(Duration::from_secs(5), async {
        while world.operations.active() > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the job ended");
    world.operations.fence();
    assert_eq!(
        refused(read(&files, "a").await).1,
        "the script was stopped."
    );
    assert_eq!(files.counts(), FileCounts::default());
}

/// Measures a whole scan at the entry limit; run by hand with `--ignored --nocapture`.
#[tokio::test]
#[ignore = "creates 250,000 files"]
async fn a_scan_at_the_entry_limit() {
    let mut world = World::new();
    world.limits = ScriptFileLimits::default();
    // 20 + 480 folders and 249,500 files.
    for folder in 0..480 {
        let parent = world
            .project()
            .join(format!("package-{}/src-{folder}", folder % 20));
        fs::create_dir_all(&parent).expect("folder");
        for file in 0..(519 + usize::from(folder < 380)) {
            fs::write(parent.join(format!("module_{file}.rs")), "").expect("file");
        }
    }
    let files = world.open();
    let scan = || {
        FileRequest::Scan(ScanRequest {
            place: files.locate("").expect("place"),
            max_depth: None,
            links: Links::Keep,
        })
    };
    let resident = |name: &str| {
        let status = fs::read_to_string("/proc/self/status").expect("status");
        let line = status.lines().find(|line| line.starts_with(name));
        line.expect("line").to_owned()
    };
    let before = resident("VmRSS");
    let start = std::time::Instant::now();
    let FileReply::Tree(tree) = ask(&files, scan()).await.expect("at the limit") else {
        panic!("not a tree");
    };
    let took = start.elapsed();
    let peak = resident("VmHWM");
    println!(
        "{} entries in {took:?}; {before}, then {peak}",
        tree.entries()
    );
    assert_eq!(tree.entries(), agent::MAX_TREE_ENTRIES);
    world.file("one-more", "");
    assert_eq!(
        refused(ask(&files, scan()).await).0,
        FileErrorKind::TooLarge
    );
}
