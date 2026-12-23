//! A local named pipe `\\.\pipe\hn-code-master-<digest of the data directory>`. Remote clients
//! are rejected and the first instance must be ours, so no other process holds the name;
//! access follows the default pipe DACL, which grants write only to the owner,
//! administrators and LocalSystem.
use crate::prelude::*;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use integrity_base::Sha256Hasher;
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};

/// The longest pipe name Windows accepts.
pub(super) const MAX_ADDRESS: usize = 256;
/// `ERROR_PIPE_BUSY`: every server instance is serving a client.
const PIPE_BUSY: i32 = 231;
/// The wait between attempts on a busy pipe; the caller's deadline bounds the retries.
const BUSY_RETRY: Duration = Duration::from_millis(50);

pub(super) fn address(data_dir: &Path) -> PathBuf {
    let mut hasher = Sha256Hasher::new();
    hasher.update(data_dir.as_os_str().as_encoded_bytes());
    let name: String = hasher
        .finalize()
        .as_bytes()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    PathBuf::from(format!(r"\\.\pipe\hn-code-master-{name}"))
}

/// A pipe leaves nothing on disk.
pub(super) struct Bound;

pub(super) struct Listener {
    name: PathBuf,
    pending: NamedPipeServer,
}

impl Listener {
    pub(super) fn bind(name: &Path) -> Result<(Self, Bound), Error> {
        let pending = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(name)
            .map_err(|source| Error::io(source, "admin pipe not created"))?;
        let name = name.to_path_buf();
        Ok((Self { name, pending }, Bound))
    }

    /// Waits for a client on the pending instance, then opens the next one.
    pub(super) async fn accept(&mut self) -> std::io::Result<NamedPipeServer> {
        self.pending.connect().await?;
        let next = ServerOptions::new()
            .reject_remote_clients(true)
            .create(&self.name)?;
        Ok(std::mem::replace(&mut self.pending, next))
    }
}

pub(super) fn remove(_name: &Path, _bound: &Bound) -> Result<(), Error> {
    Ok(())
}

pub(super) async fn connect(name: &Path) -> std::io::Result<NamedPipeClient> {
    loop {
        match ClientOptions::new().open(name) {
            Err(error) if error.raw_os_error() == Some(PIPE_BUSY) => {
                tokio::time::sleep(BUSY_RETRY).await;
            }
            opened => return opened,
        }
    }
}
