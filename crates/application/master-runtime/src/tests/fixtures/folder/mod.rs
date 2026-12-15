//! A project folder holding every kind of user work, and a byte-level view of it.
use crate::prelude::*;

use std::{collections::BTreeMap, fs, path::Path, process::Command};

/// Every file, directory and symlink under a folder, `.git` included.
pub(crate) type Contents = BTreeMap<String, Vec<u8>>;

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(repo)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

fn put(repo: &Path, path: &str, text: &str) {
    let path = repo.join(path);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, text).expect("write");
}

/// Turns `repo` into a repository with committed, stashed, staged, modified,
/// untracked and ignored work.
pub(crate) fn seed(repo: &Path) {
    fs::remove_dir_all(repo.join(".git")).expect("placeholder repository");
    git(repo, &["init", "-q", "-b", "trunk"]);
    put(repo, ".gitignore", "ignored/\n");
    put(repo, "tracked.txt", "committed\n");
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "first"]);
    put(repo, "tracked.txt", "stashed\n");
    git(repo, &["stash", "push", "-q"]);
    put(repo, "staged.txt", "staged\n");
    git(repo, &["add", "staged.txt"]);
    put(repo, "tracked.txt", "modified\n");
    put(repo, "untracked/new.txt", "untracked\n");
    put(repo, "ignored/secret.env", "ignored\n");
}

pub(crate) fn contents(root: &Path) -> Contents {
    let mut found = Contents::new();
    visit(root, root, &mut found);
    found
}

fn visit(root: &Path, dir: &Path, found: &mut Contents) {
    for entry in fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("entry").path();
        let name = path
            .strip_prefix(root)
            .expect("inside the root")
            .display()
            .to_string();
        let kind = fs::symlink_metadata(&path).expect("metadata").file_type();
        if kind.is_symlink() {
            let target = fs::read_link(&path).expect("link");
            found.insert(name, target.display().to_string().into_bytes());
        } else if kind.is_dir() {
            found.insert(format!("{name}/"), Vec::new());
            visit(root, &path, found);
        } else {
            found.insert(name, fs::read(&path).expect("file"));
        }
    }
}
