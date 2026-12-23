//! The admin channel per platform: a Unix domain socket with mode 0600 in the data
//! directory, or a local named pipe on Windows. Both carry one request and one answer.
use crate::prelude::*;

use std::path::{Path, PathBuf};

use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

/// One accepted or connected admin stream.
pub(super) trait AdminStream: AsyncRead + AsyncWrite + Send + Unpin + 'static {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> AdminStream for T {}

/// The address of the admin channel of `data_dir`.
pub(super) fn address(data_dir: &Path) -> PathBuf {
    platform::address(data_dir)
}

/// Refuses an address the platform cannot bind or connect to.
pub(super) fn check_address(address: &Path) -> Result<(), Error> {
    if address.as_os_str().len() > platform::MAX_ADDRESS {
        return Err(master_endpoint_err!(
            Invalid {
                field: "admin_socket"
            },
            format!(
                "admin socket path is longer than {} bytes; use a shorter data directory",
                platform::MAX_ADDRESS
            )
        ));
    }
    Ok(())
}

/// Identifies what [`Listener::bind`] left on disk.
pub(super) struct Bound(platform::Bound);

/// The bound admin channel.
pub(super) struct Listener(platform::Listener);

impl Listener {
    /// Binds `address` for this user only. Must run inside a Tokio runtime.
    pub(super) fn bind(address: &Path) -> Result<(Self, Bound), Error> {
        check_address(address)?;
        platform::Listener::bind(address).map(|(listener, bound)| (Self(listener), Bound(bound)))
    }

    /// The next client. Cancel safe.
    pub(super) async fn accept(&mut self) -> std::io::Result<impl AdminStream + use<>> {
        self.0.accept().await
    }
}

/// Removes what [`Listener::bind`] left on disk, if it is still there; nothing on Windows.
pub(super) fn remove(address: &Path, bound: &Bound) -> Result<(), Error> {
    platform::remove(address, &bound.0)
}

/// Connects to a running master's admin channel.
pub(super) async fn connect(address: &Path) -> Result<impl AdminStream + use<>, Error> {
    check_address(address)?;
    platform::connect(address)
        .await
        .map_err(|source| Error::io(source, "admin socket not reachable"))
}
