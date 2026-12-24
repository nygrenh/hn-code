//! What the conversation has seen of each file, for its later writes.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use agent::{Sighting, ToolContext, re_exports::BlobDigest};
use folder::{FileStamp, WorkspaceHandle, WorkspacePath};

/// The path without links, so that every name of a file means the same one.
pub(crate) fn known_as(workspace: &dyn WorkspaceHandle, path: &WorkspacePath) -> WorkspacePath {
    workspace
        .real_path(path)
        .unwrap_or_else(|_gone| path.clone())
}

/// A partial read of the version with `stamp`. A file too large to read whole has no known
/// version, nor has one that changed meanwhile.
pub(crate) fn part(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
    stamp: &FileStamp,
) -> Sighting {
    let whole = workspace.read_whole(path, workspace.limits().max_read_bytes());
    let version = whole
        .ok()
        .filter(|whole| whole.stamp() == stamp)
        .map(|whole| BlobDigest::of(whole.bytes()));
    Sighting::Part(version)
}

/// Records what the script that made this call now knows of `path`.
pub(crate) fn note(context: &ToolContext<'_>, path: &WorkspacePath, sighting: Sighting) {
    if let Some(ledger) = context.ledger() {
        ledger.record(path, sighting);
    }
}
