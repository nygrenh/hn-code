//! `admin.sock`, a Unix domain socket with mode 0600.
use crate::prelude::*;

use std::{
    fs::Metadata,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use observe_base::tracing::debug;
use tokio::net::{UnixListener, UnixStream};

/// Longest socket path the platform's `sun_path` holds, without its NUL.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
pub(super) const MAX_ADDRESS: usize = 103;
/// Longest socket path the platform's `sun_path` holds, without its NUL.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
pub(super) const MAX_ADDRESS: usize = 107;

pub(super) fn address(data_dir: &Path) -> PathBuf {
    data_dir.join(super::super::ADMIN_SOCKET_NAME)
}

/// The device and inode of the socket file.
#[derive(Eq, PartialEq)]
pub(super) struct Bound(u64, u64);

impl Bound {
    fn of(metadata: &Metadata) -> Self {
        Self(metadata.dev(), metadata.ino())
    }
}

pub(super) struct Listener(UnixListener);

impl Listener {
    /// Replaces a stale socket file, binds and sets mode 0600; removes the socket on error.
    pub(super) fn bind(path: &Path) -> Result<(Self, Bound), Error> {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_socket() => {
                std::fs::remove_file(path)
                    .map_err(|source| Error::io(source, "stale admin socket not removed"))?;
            }
            Ok(_) => {
                return Err(master_endpoint_err!(
                    Io,
                    "admin socket path holds another file"
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::io(error, "admin socket path not inspected")),
        }
        let listener = UnixListener::bind(path)
            .map_err(|source| Error::io(source, "admin socket not bound"))?;
        let private = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .and_then(|()| std::fs::symlink_metadata(path));
        match private {
            Ok(metadata) => Ok((Self(listener), Bound::of(&metadata))),
            Err(error) => {
                if let Err(removed) = std::fs::remove_file(path) {
                    debug!(error = %removed, "admin socket not removed");
                }
                Err(Error::io(error, "admin socket mode not set"))
            }
        }
    }

    pub(super) async fn accept(&mut self) -> std::io::Result<UnixStream> {
        self.0.accept().await.map(|(stream, _)| stream)
    }
}

pub(super) fn remove(path: &Path, bound: &Bound) -> Result<(), Error> {
    let removed = std::fs::symlink_metadata(path).and_then(|metadata| {
        if Bound::of(&metadata) == *bound {
            std::fs::remove_file(path)
        } else {
            Ok(())
        }
    });
    match removed {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::io(error, "admin socket not removed")),
    }
}

pub(super) async fn connect(path: &Path) -> std::io::Result<UnixStream> {
    UnixStream::connect(path).await
}
