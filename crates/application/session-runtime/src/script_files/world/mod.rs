//! The two folders of a session's scripts, and every operation on a place in them.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{fs::Metadata, sync::Arc};

use agent::{
    FileData, FileError, FileErrorKind, FileForm, FilePlace, FileReply, ReadLedger, ScanRequest,
    ScratchChange, Sighting, re_exports::BlobDigest,
};
use folder::{
    FileRead, Links, OperationControl, ScratchFolder, ScratchPath, Tree, TreeLimits,
    WorkspaceHandle,
};

use super::{ScriptFileLimits, SeenFiles, space::Space, text, tree};

/// What the blocking part of a request works with.
pub(super) struct World {
    pub(super) project: Arc<dyn WorkspaceHandle>,
    pub(super) scratch: ScratchFolder,
    pub(super) space: Space,
    pub(super) limits: ScriptFileLimits,
    /// The two roots as scripts spell them.
    pub(super) project_root: String,
    pub(super) scratch_root: String,
}

impl World {
    /// `place` as an error names it: project files by their relative path.
    pub(super) fn shown(&self, place: &FilePlace) -> String {
        match place {
            FilePlace::Project(path) if path.is_root() => self.project_root.clone(),
            FilePlace::Project(path) => tree::slashed(path.as_path()),
            FilePlace::Scratch(path) => below(&self.scratch_root, path.as_path()),
        }
    }

    fn whole(&self, place: &FilePlace) -> Result<FileRead, folder::Error> {
        let limit = self.limits.read_bytes;
        match place {
            FilePlace::Project(path) => self.project.read_whole(path, limit),
            FilePlace::Scratch(path) => self.scratch.read_whole(path, limit),
        }
    }

    fn metadata(&self, place: &FilePlace, links: Links) -> Result<Metadata, folder::Error> {
        match place {
            FilePlace::Project(path) => self.project.metadata(path, links),
            FilePlace::Scratch(path) => self.scratch.metadata(path, links),
        }
    }

    fn tree(
        &self,
        place: &FilePlace,
        limits: TreeLimits,
        control: &OperationControl,
    ) -> Result<Tree, FileError> {
        let listed = match place {
            FilePlace::Project(path) => self.project.tree(path, limits, control),
            FilePlace::Scratch(path) => self.scratch.tree(path, limits, control),
        };
        listed.map_err(|error| text::failed(&self.shown(place), true, &self.limits, error))
    }

    fn failed(&self, place: &FilePlace, error: folder::Error) -> FileError {
        text::failed(&self.shown(place), false, &self.limits, error)
    }

    /// Reads a file; the version of a project file goes to `seen`.
    pub(super) fn read(
        &self,
        place: &FilePlace,
        form: FileForm,
        seen: &SeenFiles,
    ) -> Result<(FileReply, u64), FileError> {
        let read = self.whole(place).map_err(|error| {
            if matches!(error.kind(), folder::ErrorKind::TooLarge { .. }) {
                // Only for the text; a file that shrank since shows the smallest refused size.
                let size = self.metadata(place, Links::Follow);
                let least = self.limits.read_bytes.saturating_add(1);
                let size = size.map_or(least, |metadata| metadata.len().max(least));
                let limit = self.limits.read_bytes;
                return text::too_large(&self.shown(place), size, limit).with_source(error);
            }
            self.failed(place, error)
        })?;
        let version = match place {
            FilePlace::Project(path) => {
                // Without links, so that every name of a file means the same one.
                let real = self.project.real_path(path);
                let real = real.unwrap_or_else(|_gone| path.clone());
                Some((real, BlobDigest::of(read.bytes())))
            }
            FilePlace::Scratch(_) => None,
        };
        let bytes = read.into_bytes();
        let size = bytes.len() as u64;
        let reply = match form {
            FileForm::Bytes => FileReply::Bytes(bytes),
            FileForm::Text => String::from_utf8(bytes)
                .map(FileReply::Text)
                .map_err(|error| text::not_utf8(&self.shown(place), error))?,
        };
        if let Some((path, version)) = version {
            seen.record(&path, Sighting::Whole(version));
        }
        Ok((reply, size))
    }

    pub(super) fn stat(&self, place: &FilePlace, links: Links) -> Result<FileReply, FileError> {
        self.metadata(place, links)
            .map(|metadata| FileReply::Stat(tree::stat(&metadata)))
            .map_err(|error| self.failed(place, error))
    }

    pub(super) fn list(
        &self,
        place: &FilePlace,
        control: &OperationControl,
    ) -> Result<FileReply, FileError> {
        let limits = TreeLimits::new(self.limits.list_entries).with_max_depth(Some(1));
        self.tree(place, limits, control)
            .map(|listed| FileReply::Names(tree::names(listed)))
    }

    pub(super) fn scan(
        &self,
        request: &ScanRequest,
        control: &OperationControl,
    ) -> Result<FileReply, FileError> {
        let limits = TreeLimits::new(self.limits.list_entries)
            .with_max_depth(request.max_depth)
            .with_links(request.links);
        self.tree(&request.place, limits, control)
            .map(|listed| FileReply::Tree(tree::whole(listed)))
    }

    pub(super) fn resolve(&self, place: &FilePlace) -> Result<FileReply, FileError> {
        let resolved = match place {
            FilePlace::Project(path) => self
                .project
                .real_path(path)
                .map(|real| below(&self.project_root, real.as_path())),
            FilePlace::Scratch(path) => self
                .scratch
                .real_path(path)
                .map(|real| below(&self.scratch_root, real.as_path())),
        };
        resolved
            .map(FileReply::Path)
            .map_err(|error| self.failed(place, error))
    }

    /// Changes scratch; returns the answer and the bytes written.
    pub(super) fn change(
        &self,
        change: &ScratchChange,
        control: &OperationControl,
    ) -> Result<(FileReply, u64), FileError> {
        let folder = &self.scratch;
        folder
            .create()
            .map_err(|error| self.failed(&FilePlace::Scratch(ScratchPath::root()), error))?;
        match change {
            ScratchChange::Write { path, data } => {
                let after = |_before| data.as_bytes().len() as u64;
                self.store(path, data, after, control, || {
                    folder.write(path, data.as_bytes())
                })
            }
            ScratchChange::Append { path, data } => {
                let after = |before: u64| before.saturating_add(data.as_bytes().len() as u64);
                self.store(path, data, after, control, || {
                    folder.append(path, data.as_bytes())
                })
            }
            ScratchChange::WriteAt { path, offset, data } => {
                let end = offset.saturating_add(data.as_bytes().len() as u64);
                self.store(
                    path,
                    data,
                    |before| before.max(end),
                    control,
                    || folder.write_at(path, *offset, data.as_bytes()),
                )
            }
            ScratchChange::MakeFolder {
                path,
                parents,
                exist_ok,
            } => self.space.write(folder, &self.limits, control, (0, 0), || {
                self.done(path, folder.make_folder(path, *parents, *exist_ok))
            }),
            ScratchChange::RemoveFile { path } => self.done(path, folder.remove_file(path)),
            ScratchChange::RemoveFolder { path } => self.done(path, folder.remove_folder(path)),
            ScratchChange::Rename { from, to } => {
                let missing = |path: &ScratchPath| {
                    let found = folder.metadata(path, Links::Keep);
                    found.is_err_and(|error| error.kind() == folder::ErrorKind::NotFound)
                };
                let moved = folder.rename(from, to);
                // The path that is missing is the one to name.
                let named = if moved.is_err() && !missing(from) {
                    to
                } else {
                    from
                };
                self.done(named, moved)
            }
        }
    }

    fn store(
        &self,
        path: &ScratchPath,
        data: &FileData,
        after: impl FnOnce(u64) -> u64,
        control: &OperationControl,
        write: impl FnOnce() -> Result<(), folder::Error>,
    ) -> Result<(FileReply, u64), FileError> {
        let place = FilePlace::Scratch(path.clone());
        let before = match self.metadata(&place, Links::Follow) {
            Ok(metadata) if metadata.is_file() => metadata.len(),
            Ok(_) => 0,
            Err(error) if error.kind() == folder::ErrorKind::NotFound => 0,
            Err(error) => return Err(self.failed(&place, error)),
        };
        let sizes = (before, after(before));
        self.space
            .write(&self.scratch, &self.limits, control, sizes, || {
                write().map_err(|error| self.failed(&place, error))
            })?;
        let written = FileReply::Written(data.written());
        Ok((written, data.as_bytes().len() as u64))
    }

    fn done(
        &self,
        path: &ScratchPath,
        result: Result<(), folder::Error>,
    ) -> Result<(FileReply, u64), FileError> {
        result
            .map(|()| (FileReply::Done, 0))
            .map_err(|error| self.failed(&FilePlace::Scratch(path.clone()), error))
    }
}

/// `path` below `root`, as a script spells it.
fn below(root: &str, path: &std::path::Path) -> String {
    let inside = tree::slashed(path);
    if inside.is_empty() {
        root.to_owned()
    } else {
        format!("{}/{inside}", root.trim_end_matches('/'))
    }
}
