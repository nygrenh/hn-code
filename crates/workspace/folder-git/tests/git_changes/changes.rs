//! What a snapshot pair reports, and that the folder's git data is only read.
use crate::support::{Fixture, control, git};
use folder::{ChangeKind, ChangeTracker, Changes, TrackRequest};
use hn_code_folder_git::GitChangeTracker;
use std::{collections::BTreeMap, path::Path};

/// Every file under `dir` with its contents.
fn contents(dir: &Path) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).expect("read dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("file");
                found.insert(path, bytes);
            }
        }
    }
    found
}

fn summary(changes: &Changes) -> Vec<(&str, ChangeKind, u32, u32)> {
    changes
        .files
        .iter()
        .map(|file| {
            (
                file.path.as_str(),
                file.change,
                file.insertions,
                file.deletions,
            )
        })
        .collect()
}

async fn track(request: &TrackRequest, edit: impl AsyncFnOnce()) -> Changes {
    let tracker = GitChangeTracker::default();
    let before = tracker
        .snapshot(request, &control())
        .await
        .expect("snapshot");
    edit().await;
    tracker
        .changes(request, &before, &control())
        .await
        .expect("changes")
}

#[tokio::test]
async fn only_what_changed_since_the_snapshot_is_reported() {
    let fixture = Fixture::new().await;
    fixture.repository().await;
    let repo = fixture.repo();
    fixture.write("tracked.txt", "stashed\n").await;
    git(&repo, &["stash", "push", "-q"]).await;
    fixture.write("staged.txt", "staged\n").await;
    git(&repo, &["add", "staged.txt"]).await;
    fixture.write("untracked.txt", "mine\n").await;
    let git_data = contents(&repo.join(".git"));

    let changes = track(&fixture.request(), async || {
        fixture.write("tracked.txt", "one\n2\n3\n").await;
        fixture.write("new/file.txt", "hello\n").await;
        fixture.write("ignored/build.log", "noise\n").await;
        tokio::fs::remove_file(repo.join("gone.txt"))
            .await
            .expect("remove");
    })
    .await;

    assert_eq!(
        summary(&changes),
        [
            ("gone.txt", ChangeKind::Deleted, 0, 1),
            ("new/file.txt", ChangeKind::Added, 1, 0),
            ("tracked.txt", ChangeKind::Modified, 2, 1),
        ]
    );
    let patch = String::from_utf8(changes.patch).expect("utf-8");
    assert!(patch.contains("+hello"), "{patch}");
    assert_eq!(contents(&repo.join(".git")), git_data, "git data changed");
}

#[tokio::test]
async fn an_untouched_folder_has_no_changes() {
    let fixture = Fixture::new().await;
    fixture.repository().await;
    fixture.write("untracked.txt", "mine\n").await;
    let changes = track(&fixture.request(), async || {}).await;
    assert_eq!(changes, Changes::default());
}

#[tokio::test]
async fn a_same_size_rewrite_right_after_the_snapshot_is_seen() {
    let fixture = Fixture::new().await;
    fixture.repository().await;
    let changes = track(&fixture.request(), async || {
        fixture.write("tracked.txt", "uno\ndos\n").await;
    })
    .await;
    assert_eq!(changes.files.len(), 1);
}

#[tokio::test]
async fn a_repository_without_commits_is_tracked() {
    let fixture = Fixture::new().await;
    git(&fixture.repo(), &["init", "-q"]).await;
    let changes = track(&fixture.request(), async || {
        fixture.write("first.txt", "a\n").await;
    })
    .await;
    assert_eq!(summary(&changes), [("first.txt", ChangeKind::Added, 1, 0)]);
}

#[tokio::test]
async fn the_excluded_directory_is_left_out_whether_or_not_it_is_ignored() {
    for excluded in ["state", "ignored"] {
        let fixture = Fixture::new().await;
        fixture.repository().await;
        let request = fixture.request().excluding(fixture.repo().join(excluded));
        let changes = track(&request, async || {
            fixture.write(&format!("{excluded}/db"), "x\n").await;
        })
        .await;
        assert_eq!(changes, Changes::default(), "{excluded}");
    }
}
