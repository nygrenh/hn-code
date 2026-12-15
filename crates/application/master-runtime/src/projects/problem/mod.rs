//! Why a folder cannot be registered as a project.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

/// What is wrong with a folder offered for registration.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RepoPathProblem {
    /// The path does not exist.
    Missing,
    /// The path is not a folder.
    NotFolder,
    /// The folder holds no git repository and is not inside one.
    NotRepository,
    /// The folder is inside a repository but is not its top level.
    InsideRepository,
    /// The folder is inside hn-code's own data directory.
    InsideDataDir,
    /// The master may not read the folder.
    Denied,
}
