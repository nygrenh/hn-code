//! `GitChangeTracker`: snapshots as trees in a private index and object directory.
use crate::prelude::*;

use std::{
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
};

use base::BoxFuture;
use folder::{ChangeTracker, ChangedFile, Changes, OperationControl, Snapshot, TrackRequest};

use crate::git::{Git, Output, QUERY_OUTPUT_BYTES, Stdout, check, os};

mod parse;

/// Bound for the changed-file lists.
const LIST_BYTES: usize = 8 * 1024 * 1024;
/// Bound for the unified diff; the rest is cut.
const PATCH_BYTES: usize = 1024 * 1024;
/// Keeps git from writing anything of its own next to the user's index.
const ISOLATED: &[&str] = &[
    "-c",
    "core.splitIndex=false",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.untrackedCache=false",
    "-c",
    "advice.addEmbeddedRepo=false",
];

/// Git-backed [`ChangeTracker`]. Cheap to clone; holds no repository state.
#[derive(Clone)]
pub struct GitChangeTracker {
    git: Git,
}

impl GitChangeTracker {
    /// Uses the git executable `program` (a path, or a name looked up on `PATH`).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfiguration`] for an empty program. No
    /// process starts.
    pub fn new(program: impl Into<OsString>) -> Result<Self, Error> {
        let program = program.into();
        if program.is_empty() {
            return Err(folder_git_err!(
                InvalidConfiguration,
                "git program is empty"
            ));
        }
        Ok(Self {
            git: Git::new(program),
        })
    }

    /// Git redirected to the scratch index and object directory.
    async fn private(
        &self,
        request: &TrackRequest,
        control: &OperationControl,
    ) -> Result<Git, Error> {
        let folder = request.folder().as_path();
        let objects = self.git_path(folder, "objects", control).await?;
        let scratch = request.scratch();
        Ok(self.git.with_env(vec![
            ("GIT_INDEX_FILE", scratch.join("index").into_os_string()),
            (
                "GIT_OBJECT_DIRECTORY",
                scratch.join("objects").into_os_string(),
            ),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", objects.into_os_string()),
        ]))
    }

    async fn git_path(
        &self,
        folder: &Path,
        name: &str,
        control: &OperationControl,
    ) -> Result<PathBuf, Error> {
        let output = self
            .git
            .run(
                folder,
                &[
                    os("rev-parse"),
                    os("--path-format=absolute"),
                    os("--git-path"),
                    os(name),
                ],
                control,
                Stdout::Capture(QUERY_OUTPUT_BYTES),
            )
            .await?;
        if !output.status.success() {
            return Err(folder_git_err!(NotARepository, "not a git repository"));
        }
        Ok(PathBuf::from(output.text()?))
    }

    /// Starts from a copy of the user's index, so unchanged files are not hashed again.
    async fn copy_index(
        &self,
        request: &TrackRequest,
        control: &OperationControl,
    ) -> Result<(), Error> {
        let source = self
            .git_path(request.folder().as_path(), "index", control)
            .await?;
        let objects = request.scratch().join("objects");
        let target = request.scratch().join("index");
        let copy = move || {
            std::fs::create_dir_all(objects)?;
            match std::fs::remove_file(&target) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            match std::fs::metadata(&source) {
                Ok(metadata) => {
                    std::fs::copy(&source, &target)?;
                    // Git compares file times with the index time to catch quick rewrites.
                    std::fs::File::options()
                        .write(true)
                        .open(&target)?
                        .set_modified(metadata.modified()?)
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            }
        };
        tokio::task::spawn_blocking(copy)
            .await
            .map_err(|error| folder_git_err!(Internal, "index copy did not finish", error))?
            .map_err(|error| folder_git_err!(Io, "index not copied", error))
    }

    /// The excluded path relative to the folder, unless git ignores it anyway.
    async fn exclusion(
        &self,
        request: &TrackRequest,
        control: &OperationControl,
    ) -> Result<Option<OsString>, Error> {
        let folder = request.folder().as_path();
        let Some(inside) = request
            .exclude()
            .and_then(|path| path.strip_prefix(folder).ok())
            .filter(|path| !path.as_os_str().is_empty())
        else {
            return Ok(None);
        };
        let ignored = self
            .git
            .run(
                folder,
                &[os("check-ignore"), os("-q"), os("--"), inside.as_os_str()],
                control,
                Stdout::Discard,
            )
            .await?;
        if ignored.status.success() {
            return Ok(None);
        }
        let mut spec = OsString::from(":(exclude,literal)");
        spec.push(inside);
        Ok(Some(spec))
    }

    /// Stages the whole folder into the private index and writes it as a tree.
    async fn write_tree(
        &self,
        git: &Git,
        request: &TrackRequest,
        control: &OperationControl,
    ) -> Result<String, Error> {
        let folder = request.folder().as_path();
        let exclusion = self.exclusion(request, control).await?;
        let mut add: Vec<_> = ISOLATED.iter().map(|arg| os(arg)).collect();
        add.extend([os("add"), os("-A"), os("--"), os(".")]);
        add.extend(exclusion.as_deref());
        git.ok(folder, &add, control).await?;
        let output = git
            .run(
                folder,
                &[os("write-tree")],
                control,
                Stdout::Capture(QUERY_OUTPUT_BYTES),
            )
            .await?;
        succeeded(&output, "git write-tree failed")?;
        Ok(output.text()?.to_owned())
    }

    async fn record(
        &self,
        request: &TrackRequest,
        control: &OperationControl,
    ) -> Result<Snapshot, Error> {
        check(control)?;
        self.copy_index(request, control).await?;
        let git = self.private(request, control).await?;
        self.write_tree(&git, request, control)
            .await
            .map(Snapshot::new)
    }

    async fn compare(
        &self,
        request: &TrackRequest,
        before: &Snapshot,
        control: &OperationControl,
    ) -> Result<Changes, Error> {
        check(control)?;
        let git = self.private(request, control).await?;
        let after = self.write_tree(&git, request, control).await?;
        if after == before.as_str() {
            return Ok(Changes::default());
        }
        let folder = request.folder().as_path();
        let diff = async |format: &[&str], stdout| {
            let mut arguments = vec![
                os("diff-tree"),
                os("-r"),
                os("--no-renames"),
                os("--no-ext-diff"),
                os("--no-textconv"),
                os("--no-color"),
            ];
            arguments.extend(format.iter().map(|arg| os(arg)));
            arguments.extend([os(before.as_str()), os(&after), os("--")]);
            let output = git.run(folder, &arguments, control, stdout).await?;
            succeeded(&output, "git diff-tree failed")?;
            Ok::<_, Error>(output.stdout)
        };
        let status = diff(&["-z", "--name-status"], Stdout::Capture(LIST_BYTES)).await?;
        let counts = diff(&["-z", "--numstat"], Stdout::Capture(LIST_BYTES)).await?;
        let patch = diff(&["-p"], Stdout::Truncate(PATCH_BYTES)).await?;
        let files: Vec<ChangedFile> = parse::changed_files(&status, &counts)?;
        Ok(Changes { files, patch })
    }
}

fn succeeded(output: &Output, message: &'static str) -> Result<(), Error> {
    if output.status.success() {
        Ok(())
    } else {
        Err(folder_git_err!(Git, message))
    }
}

impl Default for GitChangeTracker {
    /// Uses `git` from `PATH`.
    fn default() -> Self {
        Self {
            git: Git::new(OsString::from("git")),
        }
    }
}

impl fmt::Debug for GitChangeTracker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitChangeTracker")
            .field("git", &self.git)
            .finish()
    }
}

impl ChangeTracker for GitChangeTracker {
    fn snapshot<'a>(
        &'a self,
        request: &'a TrackRequest,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Snapshot, folder::Error>> {
        Box::pin(async move { self.record(request, control).await.map_err(to_port) })
    }

    fn changes<'a>(
        &'a self,
        request: &'a TrackRequest,
        before: &'a Snapshot,
        control: &'a OperationControl,
    ) -> BoxFuture<'a, Result<Changes, folder::Error>> {
        Box::pin(async move {
            self.compare(request, before, control)
                .await
                .map_err(to_port)
        })
    }
}

/// Translates an adapter error to the port's kind, keeping it as the source.
fn to_port(error: Error) -> folder::Error {
    let kind = match error.kind() {
        ErrorKind::NotARepository => folder::ErrorKind::NotARepository,
        ErrorKind::Spawn | ErrorKind::Git | ErrorKind::OutputTooLarge => folder::ErrorKind::Git,
        ErrorKind::Io => folder::ErrorKind::Io,
        ErrorKind::Timeout => folder::ErrorKind::Timeout,
        ErrorKind::Cancelled => folder::ErrorKind::Cancelled,
        ErrorKind::InvalidConfiguration | ErrorKind::Cleanup | ErrorKind::Internal => {
            folder::ErrorKind::Internal
        }
    };
    let message = error.message().to_owned();
    error_base::translate(error, kind, message)
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<GitChangeTracker>();
};
