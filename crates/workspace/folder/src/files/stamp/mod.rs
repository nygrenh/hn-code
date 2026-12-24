//! What tells cheaply whether a file changed.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    fs::Metadata,
    time::{Duration, SystemTime},
};

/// Size, times and identity of a file at one moment.
///
/// Different stamps mean the file may have changed; equal stamps mean it did not, as far as
/// the filesystem's clock can tell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileStamp {
    size: u64,
    /// `None` where the filesystem keeps no modification time.
    modified: Option<SystemTime>,
    identity: Identity,
}

/// Inode and the time of its last change; they catch a replaced file with a restored time.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    device: u64,
    inode: u64,
    changed: (i64, i64),
}

/// Stable Rust reads no file identity here, so size and time decide.
#[cfg(not(unix))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity;

impl FileStamp {
    /// Returns the size in bytes.
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Returns bytes that differ whenever two stamps differ. They are not a stored format.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = self.size.to_le_bytes().to_vec();
        let modified =
            self.modified
                .map(|time| match time.duration_since(SystemTime::UNIX_EPOCH) {
                    Ok(after) => (1_u8, after),
                    Err(before) => (2, before.duration()),
                });
        let (sign, distance) = modified.unwrap_or_default();
        bytes.push(sign);
        bytes.extend(distance.as_nanos().to_le_bytes());
        self.identity.add_to(&mut bytes);
        bytes
    }

    /// Whether the last change is so recent that the next one may get the same time.
    pub(super) fn is_younger_than(&self, age: Duration) -> bool {
        self.identity
            .changed()
            .or(self.modified)
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|elapsed| elapsed < age)
    }
}

impl From<&Metadata> for FileStamp {
    fn from(metadata: &Metadata) -> Self {
        Self {
            size: metadata.len(),
            modified: metadata.modified().ok(),
            identity: Identity::from(metadata),
        }
    }
}

#[cfg(unix)]
impl From<&Metadata> for Identity {
    fn from(metadata: &Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

#[cfg(not(unix))]
impl From<&Metadata> for Identity {
    fn from(_metadata: &Metadata) -> Self {
        Self
    }
}

#[cfg(unix)]
impl Identity {
    fn add_to(&self, bytes: &mut Vec<u8>) {
        bytes.extend(self.device.to_le_bytes());
        bytes.extend(self.inode.to_le_bytes());
        bytes.extend(self.changed.0.to_le_bytes());
        bytes.extend(self.changed.1.to_le_bytes());
    }

    /// Unlike the modification time, no program can set this one.
    fn changed(&self) -> Option<SystemTime> {
        let seconds = Duration::from_secs(u64::try_from(self.changed.0).ok()?);
        let nanos = Duration::from_nanos(u64::try_from(self.changed.1).ok()?);
        SystemTime::UNIX_EPOCH.checked_add(seconds.saturating_add(nanos))
    }
}

#[cfg(not(unix))]
impl Identity {
    #[expect(clippy::unused_self, reason = "the unix version has fields")]
    const fn add_to(self, _bytes: &mut Vec<u8>) {}

    #[expect(clippy::unused_self, reason = "the unix version has fields")]
    const fn changed(self) -> Option<SystemTime> {
        None
    }
}
