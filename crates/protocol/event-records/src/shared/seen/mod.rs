//! Which versions of the project's files a branch has seen.
use crate::prelude::*;

use integrity_base::BlobDigest;
use serde::{Deserialize, Serialize};

use crate::{
    BlobRef, BoundedText, BoundedVec,
    check::{Check, CheckMode},
};

/// Media type of a blob that holds encoded [`SeenFiles`].
pub const SEEN_FILES_MEDIA_TYPE: &str = "application/vnd.hn-code.seen-files+postcard";

/// What a script did to its branch's [`SeenFiles`]. Closed (E7).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum SeenFilesUpdate {
    /// It saw no version that the branch did not know.
    #[default]
    Unchanged,
    /// The blob holds everything the branch has seen now.
    Stored(BlobRef),
    /// It was cut off, so nobody knows what it saw.
    Lost,
}

/// Every project file that a branch has seen, the one seen longest ago first.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeenFiles {
    /// Whether a file that is not listed was certainly never seen.
    pub complete: bool,
    pub files: BoundedVec<SeenFile, 10_000>,
}

/// One file and the version of it that was seen.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeenFile {
    /// Relative to the project folder, with `/`.
    pub path: BoundedText<4096>,
    pub version: SeenVersion,
}

/// The version of a file that was seen. Closed (E7).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SeenVersion {
    /// The digest of its whole content.
    Known(#[serde(with = "crate::serde_with::blob_digest")] BlobDigest),
    /// Some version, but not which.
    Unknown,
}

impl SeenFiles {
    /// Encodes the files as a blob holds them.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidField`] for an empty path, and [`ErrorKind::Encode`].
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        self.check(CheckMode::Write)?;
        serde_base::encode(self)
            .map_err(|error| records_err!(Encode, "seen files cannot be encoded", error))
    }

    /// Decodes the content of a blob of [`SEEN_FILES_MEDIA_TYPE`].
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidField`] for an empty path, and those of a strict decode.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let seen: Self =
            serde_base::decode_strict(bytes).map_err(crate::encoded::map_decode_error)?;
        seen.check(CheckMode::Read)?;
        Ok(seen)
    }
}

fn invalid(message: &'static str) -> Error {
    records_err!(
        InvalidField {
            field: "seen_files"
        },
        message
    )
}

impl Check for SeenFiles {
    fn check(&self, _: CheckMode) -> Result<(), Error> {
        if self.files.iter().any(|file| file.path.is_empty()) {
            return Err(invalid("a seen file has no path"));
        }
        Ok(())
    }
}

impl Check for SeenFilesUpdate {
    fn check(&self, mode: CheckMode) -> Result<(), Error> {
        let Self::Stored(blob) = self else {
            return Ok(());
        };
        blob.check(mode)?;
        if blob.media_type.as_str() != SEEN_FILES_MEDIA_TYPE {
            return Err(invalid("seen files blob has the wrong type"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
