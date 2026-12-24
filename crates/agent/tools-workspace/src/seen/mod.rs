//! What a calling script has seen of each file, for its later writes.
#![expect(unused_imports, reason = "the mandatory prelude import is unused here")]
use crate::prelude::*;

use agent::{FileVersion, ToolContext, re_exports::BlobDigest};
use folder::{FileStamp, WorkspacePath};

/// The version whose whole content is `bytes`.
pub(crate) fn whole(stamp: FileStamp, bytes: &[u8]) -> FileVersion {
    FileVersion::read_whole(stamp, BlobDigest::of(bytes))
}

/// Records that the script, when one made this call, now knows `version` of `path`.
pub(crate) fn note(context: &ToolContext<'_>, path: &WorkspacePath, version: FileVersion) {
    if let Some(ledger) = context.ledger() {
        ledger.record(path, version);
    }
}
