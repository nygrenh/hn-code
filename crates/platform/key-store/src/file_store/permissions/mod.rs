//! Ownership and mode checks for the file backend. Unix only: off unix std exposes no
//! owner or mode, so the checks pass and files inherit the parent's ACL.
use crate::prelude::*;

use std::{
    fs::{self, Metadata, OpenOptions},
    io,
    path::{Path, PathBuf},
};

use super::{io_error, sync_directory};

/// The effective uid that must own the store, learned from a probe file.
#[derive(Clone, Copy, Debug)]
pub(super) struct Owner {
    #[cfg_attr(not(unix), expect(dead_code, reason = "std has no owner off unix"))]
    uid: Option<u32>,
}

impl Owner {
    /// Creates and removes a probe file in `root`; its owner is the effective uid.
    pub(super) fn probe(root: &Path, probe: &Path) -> Result<Self, Error> {
        check_directory(root, &Self { uid: None })?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        private_file_options(&mut options);
        let file = options.open(probe).map_err(io_error)?;
        let metadata = file.metadata();
        drop(file);
        fs::remove_file(probe).map_err(io_error)?;
        Ok(Self {
            uid: uid_of(&metadata.map_err(io_error)?),
        })
    }
}

/// Creates missing components of `root` with mode `0700`, fsyncing each parent.
pub(super) fn create_private_dir(root: &Path) -> Result<(), Error> {
    let mut missing: Vec<PathBuf> = Vec::new();
    let mut current = root;
    loop {
        match fs::symlink_metadata(current) {
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(current.to_path_buf());
                match current.parent() {
                    Some(parent) if !parent.as_os_str().is_empty() => current = parent,
                    _ => break,
                }
            }
            Err(error) => return Err(io_error(error)),
        }
    }
    for directory in missing.iter().rev() {
        let mut builder = fs::DirBuilder::new();
        private_dir_options(&mut builder);
        match builder.create(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(error)),
        }
        if let Some(parent) = directory.parent().filter(|p| !p.as_os_str().is_empty()) {
            sync_directory(parent).map_err(io_error)?;
        }
    }
    Ok(())
}

/// Requires `root` to be a real directory, owned by `owner`, closed to group/others.
pub(super) fn check_directory(root: &Path, owner: &Owner) -> Result<(), Error> {
    let metadata = fs::symlink_metadata(root).map_err(io_error)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(key_store_err!(
            InsecurePermissions,
            "key-store root is not a real directory"
        ));
    }
    check_mode_and_owner(&metadata, owner, "key-store root permissions are too open")
}

/// Requires a record to be a regular file, owned by `owner`, closed to group/others.
pub(super) fn check_file(metadata: &Metadata, owner: &Owner) -> Result<(), Error> {
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(key_store_err!(
            InsecurePermissions,
            "key-store record is not a regular file"
        ));
    }
    check_mode_and_owner(metadata, owner, "key-store record permissions are too open")
}

#[cfg(unix)]
fn check_mode_and_owner(
    metadata: &Metadata,
    owner: &Owner,
    message: &'static str,
) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;
    if metadata.mode() & 0o077 != 0 {
        return Err(key_store_err!(InsecurePermissions, message));
    }
    if owner.uid.is_some_and(|uid| uid != metadata.uid()) {
        return Err(key_store_err!(
            InsecurePermissions,
            "key-store path is not owned by the effective user"
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_mode_and_owner(_: &Metadata, _: &Owner, _: &'static str) -> Result<(), Error> {
    Ok(())
}

/// Rejects a file whose identity changed between `lstat` and `open`.
#[cfg(unix)]
pub(super) fn check_same_file(before: &Metadata, opened: &Metadata) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;
    if before.dev() != opened.dev() || before.ino() != opened.ino() {
        return Err(key_store_err!(
            InsecurePermissions,
            "key-store record changed while opening"
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn check_same_file(_: &Metadata, _: &Metadata) -> Result<(), Error> {
    Ok(())
}

#[cfg(unix)]
fn uid_of(metadata: &Metadata) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    Some(metadata.uid())
}

#[cfg(not(unix))]
fn uid_of(_: &Metadata) -> Option<u32> {
    None
}

#[cfg(unix)]
pub(super) fn private_file_options(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
}

#[cfg(not(unix))]
pub(super) fn private_file_options(_: &mut OpenOptions) {}

#[cfg(unix)]
fn private_dir_options(builder: &mut fs::DirBuilder) {
    use std::os::unix::fs::DirBuilderExt;
    builder.mode(0o700);
}

#[cfg(not(unix))]
fn private_dir_options(_: &mut fs::DirBuilder) {}
