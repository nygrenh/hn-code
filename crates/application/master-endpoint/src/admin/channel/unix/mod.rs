//! `admin.sock`, a Unix domain socket with mode 0600.
use crate::prelude::*;

use std::{
    os::unix::fs::{FileTypeExt, PermissionsExt},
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

pub(super) struct Listener(UnixListener);

impl Listener {
    /// Replaces a stale socket file, binds and sets mode 0600; removes the socket on error.
    pub(super) fn bind(path: &Path) -> Result<Self, Error> {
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
        if let Err(error) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
            if let Err(removed) = std::fs::remove_file(path) {
                debug!(error = %removed, "admin socket not removed");
            }
            return Err(Error::io(error, "admin socket mode not set"));
        }
        Ok(Self(listener))
    }

    pub(super) async fn accept(&mut self) -> std::io::Result<UnixStream> {
        self.0.accept().await.map(|(stream, _)| stream)
    }
}

pub(super) fn remove(path: &Path) -> Result<(), Error> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::io(error, "admin socket not removed")),
    }
}

pub(super) async fn connect(path: &Path) -> std::io::Result<UnixStream> {
    UnixStream::connect(path).await
}
