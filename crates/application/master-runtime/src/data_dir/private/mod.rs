//! Private directories and files per platform. Unix sets and checks mode bits and the
//! owner uid; Windows has no mode bits in std, so entries inherit the parent's ACL and only
//! the entry type is checked.
use crate::prelude::*;

use std::{
    fs::{DirBuilder, Metadata, OpenOptions},
    path::Path,
};

/// The user that must own the data directory; empty off unix.
#[derive(Clone, Copy, Debug)]
pub(super) struct Owner {
    #[cfg(unix)]
    uid: u32,
}

/// A builder creating directories readable by the owner only.
#[cfg(unix)]
pub(super) fn dir_builder() -> DirBuilder {
    let mut builder = DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

#[cfg(not(unix))]
pub(super) fn dir_builder() -> DirBuilder {
    DirBuilder::new()
}

/// Restricts a file opened with `options` to the owner.
pub(super) fn owner_only(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}

/// Whether `metadata` is owned by `owner` and closed to group and others.
#[cfg(unix)]
pub(super) fn is_private(metadata: &Metadata, owner: Owner) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.uid() == owner.uid && metadata.mode() & 0o077 == 0
}

/// Off unix std exposes no owner or mode; the entry type is checked by the caller.
#[cfg(not(unix))]
pub(super) fn is_private(_metadata: &Metadata, _owner: Owner) -> bool {
    true
}

/// Whether both describe one file; the caller holds one of them open, so its inode is not reused.
#[cfg(unix)]
pub(super) fn is_same_file(held: &Metadata, found: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (held.dev(), held.ino()) == (found.dev(), found.ino())
}

/// Off unix std exposes no stable file identity.
#[cfg(not(unix))]
pub(super) fn is_same_file(_held: &Metadata, _found: &Metadata) -> bool {
    true
}

/// ` (mode 0755)` on unix, empty elsewhere.
#[cfg(unix)]
pub(super) fn mode_note(metadata: &Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!(" (mode {:04o})", metadata.mode() & 0o7777)
}

#[cfg(not(unix))]
pub(super) fn mode_note(_metadata: &Metadata) -> String {
    String::new()
}

/// Learns the effective uid from a probe file, since std exposes no `geteuid`.
#[cfg(unix)]
pub(super) fn owner(root: &Path) -> Result<Owner, Error> {
    use std::os::unix::fs::MetadataExt;
    let probe = root.join(format!(".uid-probe-{}", std::process::id()));
    let file = owner_only(OpenOptions::new().write(true).create_new(true))
        .open(&probe)
        .map_err(|source| Error::io(source, "uid probe not created"))?;
    let uid = file
        .metadata()
        .map_err(|source| Error::io(source, "uid probe unreadable"))?
        .uid();
    drop(file);
    std::fs::remove_file(&probe).map_err(|source| Error::io(source, "uid probe not removed"))?;
    Ok(Owner { uid })
}

#[cfg(not(unix))]
pub(super) fn owner(_root: &Path) -> Result<Owner, Error> {
    Ok(Owner {})
}
