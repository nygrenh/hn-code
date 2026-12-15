//! Blocking reads of the local filesystem for the folder browser.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::path::{Path, PathBuf};

use client_present::FolderProblem;

/// Folders listed at most; a larger folder is cut.
const MAX_ENTRIES: usize = 500;

/// A Git repository, and where its head points.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Repo {
    pub(crate) head: Option<String>,
}

/// A folder below the listed one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) repo: Option<Repo>,
}

/// The folders of one folder, and what it is itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Listing {
    pub(crate) path: String,
    pub(crate) repo: Option<Repo>,
    /// The repository this folder is inside of, when it is not one itself.
    pub(crate) top: Option<String>,
    pub(crate) entries: Vec<Entry>,
}

/// The home folder written as `~`.
pub(crate) fn shorten(path: &Path) -> String {
    let shown = match std::env::home_dir().and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    };
    shown
}

/// `path` with a leading `~` replaced by the home folder.
pub(crate) fn expand(path: &str) -> PathBuf {
    let path = path.trim();
    let rest = path
        .strip_prefix("~/")
        .or_else(|| path.strip_prefix("~\\"))
        .or_else(|| (path == "~").then_some(""));
    match (rest, std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// Whether `path` starts at the root or at the home folder.
pub(crate) fn absolute(path: &str) -> bool {
    let path = path.trim();
    path == "~"
        || path.starts_with("~/")
        || path.starts_with("~\\")
        || Path::new(path).is_absolute()
        || path.starts_with('/')
}

fn repo_at(dir: &Path) -> Option<Repo> {
    let git = dir.join(".git");
    // A linked worktree has a `.git` file, a clone a directory.
    let meta = std::fs::symlink_metadata(&git).ok()?;
    let head = meta
        .is_dir()
        .then(|| std::fs::read_to_string(git.join("HEAD")).ok())
        .flatten()
        .and_then(|text| head_name(&text));
    Some(Repo { head })
}

/// The branch a `HEAD` file names, or the start of a detached commit.
fn head_name(text: &str) -> Option<String> {
    let text = text.trim();
    match text.strip_prefix("ref: refs/heads/") {
        Some(branch) => Some(branch.to_owned()),
        None => text.get(..7).map(str::to_owned),
    }
}

fn top_repo(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .skip(1)
        .find(|ancestor| repo_at(ancestor).is_some())
        .map(Path::to_path_buf)
}

fn problem_of(error: &std::io::Error) -> FolderProblem {
    match error.kind() {
        std::io::ErrorKind::NotFound => FolderProblem::Missing,
        std::io::ErrorKind::PermissionDenied => FolderProblem::NoAccess,
        _ => FolderProblem::Unreadable,
    }
}

/// Lists the folders in `path`.
///
/// Blocks on the filesystem; run it off the UI thread.
pub(crate) fn list(path: &str) -> Result<Listing, FolderProblem> {
    if path.trim().is_empty() {
        return Err(FolderProblem::Empty);
    }
    if !absolute(path) {
        return Err(FolderProblem::Relative);
    }
    let dir = expand(path);
    let meta = std::fs::metadata(&dir).map_err(|error| problem_of(&error))?;
    if !meta.is_dir() {
        return Err(FolderProblem::NotAFolder);
    }
    let mut entries: Vec<Entry> = std::fs::read_dir(&dir)
        .map_err(|error| problem_of(&error))?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let path = entry.path();
            (!name.starts_with('.') && path.is_dir()).then(|| Entry {
                repo: repo_at(&path),
                path: shorten(&path),
                name,
            })
        })
        .take(MAX_ENTRIES)
        .collect();
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    let repo = repo_at(&dir);
    Ok(Listing {
        path: shorten(&dir),
        top: repo
            .is_none()
            .then(|| top_repo(&dir))
            .flatten()
            .map(|top| shorten(&top)),
        repo,
        entries,
    })
}

/// A project folder as the master will register it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Picked {
    /// What is sent to the master: absolute when this computer is the master's.
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) head: Option<String>,
}

impl Picked {
    /// A folder of another computer, which cannot be read from here.
    pub(crate) fn unchecked(path: &str) -> Self {
        let path = path.trim().to_owned();
        Self {
            name: basename(&path),
            path,
            head: None,
        }
    }
}

/// The last part of `path`.
pub(crate) fn basename(path: &str) -> String {
    path.trim()
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// Whether `path` is the top folder of a repository on this computer.
///
/// Blocks on the filesystem; run it off the UI thread.
pub(crate) fn check(path: &str) -> Result<Picked, FolderProblem> {
    if path.trim().is_empty() {
        return Err(FolderProblem::Empty);
    }
    if !absolute(path) {
        return Err(FolderProblem::Relative);
    }
    let dir = expand(path);
    let meta = std::fs::metadata(&dir).map_err(|error| problem_of(&error))?;
    if !meta.is_dir() {
        return Err(FolderProblem::NotAFolder);
    }
    match repo_at(&dir) {
        Some(repo) => Ok(Picked {
            path: dir.display().to_string(),
            name: basename(&dir.display().to_string()),
            head: repo.head,
        }),
        None => Err(match top_repo(&dir) {
            Some(top) => FolderProblem::InsideRepository { top: shorten(&top) },
            None => FolderProblem::NotRepository,
        }),
    }
}

/// The folder the program started in, when it is a repository top.
pub(crate) fn check_here(dir: &Path) -> Option<Picked> {
    check(&dir.display().to_string()).ok()
}

#[cfg(test)]
mod tests;
