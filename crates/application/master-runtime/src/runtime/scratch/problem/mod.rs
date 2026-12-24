//! Why a scratch path cannot be read.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// Why [`crate::MasterRuntime::list_scratch`] or [`crate::MasterRuntime::read_scratch`]
/// refused a path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScratchProblem {
    /// Nothing is there.
    Missing,
    /// A folder is needed.
    NotFolder,
    /// A file is needed and this is a folder.
    IsFolder,
    /// A pipe, socket or device.
    NotFile,
    /// The path leads out of the scratch folder.
    Outside,
    /// The path holds a stand-in for a name that is not UTF-8.
    NotUtf8,
    /// The master may not read it.
    Denied,
    /// The file is not the version that the earlier part came from, or never stops changing.
    Changed,
}
