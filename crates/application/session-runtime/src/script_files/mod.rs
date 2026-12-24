//! File access of a session's scripts: the project to read, scratch to change.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    fmt,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use agent::{
    Entry, FileAccess, FileCounts, FileError, FileErrorKind, FilePlace, FileReply, FileRequest,
    OperationEnd, OperationKind, OperationRequest, OperationSupervisor, ScriptFiles, ScriptFolders,
    re_exports::BoxFuture,
};
use folder::{OperationControl, ScratchFolder, ScratchPath, WorkspaceHandle, WorkspacePath};
use runtime_base::{BlockingPool, CancellationToken};
use session::re_exports::ToolCallId;

pub(crate) use ledger::SeenFiles;
pub use limits::ScriptFileLimits;
use world::World;

mod ledger;
mod limits;
mod space;
mod text;
mod tree;
mod world;

#[cfg(test)]
mod tests;

/// The files of a turn's scripts, before one of them opens. A cheap handle.
#[derive(Clone)]
pub(crate) struct ScriptFileAccess {
    folders: Arc<ScriptFolders>,
    world: Arc<World>,
    blocking: BlockingPool,
}

impl ScriptFileAccess {
    /// Bundles the folders; `scratch` need not exist yet.
    pub(crate) fn new(
        project: Arc<dyn WorkspaceHandle>,
        scratch: &Path,
        access: FileAccess,
        limits: ScriptFileLimits,
        blocking: BlockingPool,
    ) -> Self {
        // Scripts use `/` paths only, so on Windows they see made-up roots.
        let (project_root, scratch_root) = if cfg!(windows) {
            ("/project".to_owned(), "/scratch".to_owned())
        } else {
            let text = |path: &Path| path.to_string_lossy().into_owned();
            (text(project.root()), text(scratch))
        };
        Self {
            folders: Arc::new(ScriptFolders {
                project: project_root.clone(),
                scratch: scratch_root.clone(),
                access,
            }),
            world: Arc::new(World {
                project,
                scratch: ScratchFolder::new(scratch.to_path_buf()),
                space: space::Space::default(),
                limits,
                project_root,
                scratch_root,
            }),
            blocking,
        }
    }

    /// The files of the script `call`, whose work `operations` supervises and whose branch
    /// has seen `seen`.
    pub(crate) fn open(
        &self,
        call: ToolCallId,
        operations: Box<dyn OperationSupervisor>,
        seen: SeenFiles,
    ) -> SessionFiles {
        SessionFiles {
            access: self.clone(),
            call,
            operations,
            seen: Arc::new(seen),
            counts: Mutex::new(FileCounts::default()),
        }
    }
}

/// The files of one script.
pub(crate) struct SessionFiles {
    access: ScriptFileAccess,
    call: ToolCallId,
    operations: Box<dyn OperationSupervisor>,
    seen: Arc<SeenFiles>,
    counts: Mutex<FileCounts>,
}

impl fmt::Debug for SessionFiles {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionFiles")
            .field("call", &self.call)
            .field("folders", &self.access.folders)
            .finish_non_exhaustive()
    }
}

/// What a request does to the counts.
#[derive(Clone, Copy)]
enum Counted {
    Read(u64),
    Listing,
    Change(u64),
    Nothing,
}

impl SessionFiles {
    pub(crate) fn seen(&self) -> &SeenFiles {
        &self.seen
    }

    /// The path that errors name, and whether the request lists a folder.
    fn describe(&self, request: &FileRequest) -> (String, bool) {
        let shown = |place| self.access.world.shown(place);
        match request {
            FileRequest::Read { place, .. }
            | FileRequest::Stat { place, .. }
            | FileRequest::Resolve { place } => (shown(place), false),
            FileRequest::List { place } => (shown(place), true),
            FileRequest::Scan(scan) => (shown(&scan.place), true),
            FileRequest::Change(_) => ("SCRATCH".to_owned(), false),
        }
    }

    /// Runs `request` on the blocking pool under the script's operation supervisor.
    async fn run(
        &self,
        request: FileRequest,
        cancellation: CancellationToken,
    ) -> Result<(FileReply, Counted), FileError> {
        let limits = self.access.world.limits;
        let (path, lists) = self.describe(&request);
        let deadline = Instant::now() + limits.deadline;
        let late = move || text::timed_out(&path, lists, &limits);
        let queued_late = late.clone();
        let guard = self
            .operations
            .begin(OperationRequest {
                call_id: self.call,
                kind: OperationKind::Blocking,
                task: "script-files",
                cancellation: cancellation.clone(),
                deadline,
            })
            .map_err(|error| text::cancelled().with_source(error))?;
        let world = Arc::clone(&self.access.world);
        let seen = Arc::clone(&self.seen);
        let control = OperationControl::new(deadline, cancellation.clone());
        // A dropped future leaves the job to run or to be dropped with its guard.
        let job = move || match guard.enter() {
            Entry::Proceed => {
                let answer = perform(&world, &seen, &request, &control);
                guard.finish(if answer.is_ok() {
                    OperationEnd::Completed
                } else {
                    OperationEnd::Failed
                });
                answer
            }
            entry => {
                guard.finish(OperationEnd::Completed);
                Err(if entry == Entry::Cancelled {
                    text::cancelled()
                } else {
                    queued_late()
                })
            }
        };
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(text::cancelled()),
            answer = self.access.blocking.run_by(deadline, "script-files", job) => {
                answer.map_err(text::busy)?
            }
            () = tokio::time::sleep_until(deadline.into()) => Err(late()),
        }
    }

    fn count(&self, counted: Counted) {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let add = |count: &mut u64, more| *count = count.saturating_add(more);
        match counted {
            Counted::Read(bytes) => {
                add(&mut counts.files_read, 1);
                add(&mut counts.bytes_read, bytes);
            }
            Counted::Listing => add(&mut counts.listings, 1),
            Counted::Change(bytes) => {
                add(&mut counts.scratch_writes, 1);
                add(&mut counts.scratch_bytes, bytes);
            }
            Counted::Nothing => {}
        }
    }
}

/// The blocking part of one request.
fn perform(
    world: &World,
    seen: &SeenFiles,
    request: &FileRequest,
    control: &OperationControl,
) -> Result<(FileReply, Counted), FileError> {
    match request {
        FileRequest::Read { place, form } => world
            .read(place, *form, seen)
            .map(|(reply, bytes)| (reply, Counted::Read(bytes))),
        FileRequest::Stat { place, links } => world
            .stat(place, *links)
            .map(|reply| (reply, Counted::Nothing)),
        FileRequest::List { place } => world
            .list(place, control)
            .map(|reply| (reply, Counted::Listing)),
        FileRequest::Scan(scan) => world
            .scan(scan, control)
            .map(|reply| (reply, Counted::Listing)),
        FileRequest::Resolve { place } => {
            world.resolve(place).map(|reply| (reply, Counted::Nothing))
        }
        FileRequest::Change(change) => world
            .change(change, control)
            .map(|(reply, bytes)| (reply, Counted::Change(bytes))),
    }
}

/// The parts of the `/` path `text`, each `..` taking away the one before it.
fn parts(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    for part in text.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    parts
}

impl ScriptFiles for SessionFiles {
    fn folders(&self) -> &ScriptFolders {
        &self.access.folders
    }

    fn locate(&self, path: &str) -> Result<FilePlace, FileError> {
        let folders = &self.access.folders;
        let absolute = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("{}/{path}", folders.project)
        };
        let named = parts(&absolute);
        let inside = |root: &str| {
            let rest = named.strip_prefix(parts(root).as_slice());
            rest.map(|rest| rest.join("/"))
        };
        // Scratch first: the data directory may lie in the project, which then hides it.
        let place = if let Some(rest) = inside(&folders.scratch) {
            ScratchPath::new(rest).map(FilePlace::Scratch)
        } else if let Some(rest) = inside(&folders.project) {
            WorkspacePath::new(rest).map(FilePlace::Project)
        } else {
            return Err(text::outside(path));
        };
        place.map_err(|error| {
            let kind = match error.kind() {
                folder::ErrorKind::PathEscape => FileErrorKind::Permission,
                _ => FileErrorKind::Other,
            };
            FileError::new(kind, format!("'{path}': {}.", error.message())).with_source(error)
        })
    }

    fn call<'a>(
        &'a self,
        request: FileRequest,
        cancellation: CancellationToken,
    ) -> BoxFuture<'a, Result<FileReply, FileError>> {
        Box::pin(async move {
            let changes = matches!(request, FileRequest::Change(_));
            if changes && self.access.folders.access == FileAccess::ReadOnly {
                return Err(text::read_only());
            }
            let (reply, counted) = self.run(request, cancellation).await?;
            self.count(counted);
            Ok(reply)
        })
    }

    fn counts(&self) -> FileCounts {
        *self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ScriptFileAccess>();
    assert_send_sync::<SessionFiles>();
};
