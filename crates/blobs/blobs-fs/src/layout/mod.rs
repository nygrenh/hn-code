use crate::prelude::*;

use std::path::{Path, PathBuf};

use blobs::BlobDigest;
use id_base::UploadId;

/// Session-relative paths. Every path is built from a typed id, so no caller
/// string ever becomes a path component.
#[derive(Clone, Debug)]
pub(crate) struct Layout {
    root: PathBuf,
}

impl Layout {
    pub(crate) fn new(root: PathBuf) -> Result<Self, Error> {
        if !root.is_absolute() {
            return Err(blobs_fs_err!(
                InvalidRoot,
                "session directory must be absolute"
            ));
        }
        Ok(Self { root })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }
    pub(crate) fn sha256_dir(&self) -> PathBuf {
        self.root.join("blobs").join("sha256")
    }
    pub(crate) fn tmp_dir(&self) -> PathBuf {
        self.root.join("blobs").join("tmp")
    }
    pub(crate) fn shard_dir(&self, digest: BlobDigest) -> PathBuf {
        self.sha256_dir().join(shard_name(digest))
    }
    pub(crate) fn blob_path(&self, digest: BlobDigest) -> PathBuf {
        self.shard_dir(digest).join(digest.to_string())
    }
    pub(crate) fn uploads_dir(&self) -> PathBuf {
        self.root.join("uploads")
    }
    pub(crate) fn upload_dir(&self, id: UploadId) -> PathBuf {
        self.uploads_dir().join(id.to_string())
    }
    pub(crate) fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }
    pub(crate) fn spool_path(&self, key: SpoolKey) -> PathBuf {
        self.logs_dir().join(format!("{key}.out"))
    }
}

/// Two lowercase hex digits of the first digest byte.
pub(crate) fn shard_name(digest: BlobDigest) -> String {
    let first = digest.as_bytes().first().copied().unwrap_or_default();
    format!("{first:02x}")
}
