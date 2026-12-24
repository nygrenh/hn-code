//! File access of a script: reads and listings of the project, and its scratch folder.
//!
//! A project file changes only through the `write` and `edit` tools, so that policy, approval
//! and the record apply. [`FileRequest`] therefore has no form that changes the project.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use base::BoxFuture;
use folder::{ScratchPath, WorkspacePath};
use runtime_base::CancellationToken;

pub use error::{FileError, FileErrorKind};
pub use ledger::{ReadLedger, Sighting, Standing};
pub use reply::{
    FileCounts, FileKind, FileReply, FileStat, FileTree, MAX_TREE_ENTRIES, TreeEntry, TreeFolder,
};
pub use request::{FileData, FileForm, FileRequest, ScanRequest, ScratchChange};

mod error;
mod ledger;
mod reply;
mod request;

/// A path a script named, by the folder it lies in.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum FilePlace {
    /// In the project folder.
    Project(WorkspacePath),
    /// In the session's scratch folder.
    Scratch(ScratchPath),
}

/// What a script may do with files. The project itself is never writable directly.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FileAccess {
    /// Reads and listings only, as in "Answer questions" mode.
    ReadOnly,
    /// Scratch changes as well, as in "Plan first" mode.
    ScratchOnly,
    /// Scratch changes, and project writes through the `write` tool.
    ReadWrite,
}

/// The folders of a script, as the script spells them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScriptFolders {
    /// Absolute path of the project folder.
    pub project: String,
    /// Absolute path of the scratch folder.
    pub scratch: String,
    /// What the script may do with them.
    pub access: FileAccess,
}

/// The files of one script invocation. Open and object-safe.
///
/// The implementation checks every path and the access again; a request is untrusted.
pub trait ScriptFiles: Send + Sync {
    /// Returns the folders a script sees. Pure.
    fn folders(&self) -> &ScriptFolders;

    /// Finds the folder that `path` lies in, so that a project write can go to the `write` tool.
    ///
    /// `path` is as the script spelled it; a relative one starts at the project folder. The
    /// place is lexical: [`Self::call`] checks links.
    ///
    /// # Errors
    ///
    /// [`FileErrorKind::Permission`] for a path outside both folders or one that names git
    /// metadata, [`FileErrorKind::Other`] for a path that is invalid. No side effects.
    fn locate(&self, path: &str) -> Result<FilePlace, FileError>;

    /// Reads, lists or changes scratch. Never changes the project.
    ///
    /// # Errors
    ///
    /// A [`FileError`] whose text the script sees. A failed listing gives no partial list. A
    /// failed scratch change may have happened in part.
    ///
    /// # Deadlines and cancellation
    ///
    /// The implementation bounds each request by size and time. `cancellation` ends the wait
    /// early with an error. Blocking work that has started runs to its end under the operation
    /// supervisor, also when the future is dropped, so a scratch change may still happen.
    /// Requests of one script are made one at a time and take effect in that order.
    fn call<'a>(
        &'a self,
        request: FileRequest,
        cancellation: CancellationToken,
    ) -> BoxFuture<'a, Result<FileReply, FileError>>;

    /// Returns what the script did so far; a failed request counts nothing.
    fn counts(&self) -> FileCounts;
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn ScriptFiles>();
    assert_send_sync::<dyn ReadLedger>();
    assert_send_sync::<FileRequest>();
    assert_send_sync::<FileReply>();
    assert_send_sync::<FileError>();
};
