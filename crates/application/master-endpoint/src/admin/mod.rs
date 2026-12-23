//! The local admin socket (decision E-P3-1): `admin.sock` in the data directory, mode 0600,
//! or a local named pipe on Windows (see `channel`), accepting `CreateInvite` and a local
//! `RevokeDevice`, and the `hn-code://pair?…` invite link.
//!
//! Wire format, one line each way (at most 1 KiB request, 2 KiB answer):
//! - `create-invite <ttl_s> <label, percent-encoded>` is answered with `ok <uri>` or
//!   `err <reason>`. The answer carries the one-time code; it is never logged.
//! - `revoke-device <device id>` is answered with `ok revoked`, `ok already-revoked`,
//!   `err unknown-device` or `err <reason>`.
use crate::prelude::*;

use std::{
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use master_runtime::MasterRuntime;
use observe_base::tracing::{debug, info, warn};
use runtime_base::CancellationToken;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    task::{JoinHandle, JoinSet},
};

pub use invite::request_invite;
pub use link::{InviteLink, invite_link};
pub use revoke::{AdminRevocation, request_revoke};

use crate::DeviceConnections;
use channel::{AdminStream, Bound, Listener};

mod channel;
mod invite;
mod link;
mod revoke;

/// The socket's file name inside the master data directory (unix).
pub const ADMIN_SOCKET_NAME: &str = "admin.sock";
/// Longest request line.
const MAX_REQUEST: u64 = 1_024;
/// Longest answer line.
const MAX_ANSWER: u64 = 2_048;
/// One admin exchange.
const EXCHANGE_DEADLINE: Duration = Duration::from_secs(10);
/// Concurrent admin connections.
const MAX_ADMIN_CONNECTIONS: usize = 4;

/// The admin channel of `data_dir`: `<data_dir>/admin.sock` on unix, a named pipe
/// derived from the data directory on Windows.
pub fn admin_socket_path(data_dir: &Path) -> PathBuf {
    channel::address(data_dir)
}

/// The served admin socket. [`Self::shutdown`] stops it and removes the socket file;
/// dropping it only stops it.
pub struct AdminSocket {
    path: PathBuf,
    bound: Bound,
    token: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl fmt::Debug for AdminSocket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AdminSocket")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Drop for AdminSocket {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// What every admin exchange may use.
struct Context {
    runtime: Arc<MasterRuntime>,
    connections: DeviceConnections,
    endpoints: Vec<String>,
}

impl AdminSocket {
    /// Binds `<data_dir>/admin.sock` with mode 0600, replacing a stale socket file (a
    /// local named pipe on Windows). Serves invites created as the master with
    /// `endpoints` in their links, and local revocations that close the revoked device's
    /// `connections`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] on `admin_socket` when the socket path is too long for the
    /// platform; [`ErrorKind::Io`] when the path holds something other than a socket, or
    /// binding or setting the mode fails; [`ErrorKind::Internal`] without a Tokio runtime.
    /// A socket bound before a failure is removed.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub fn start(
        data_dir: &Path,
        runtime: Arc<MasterRuntime>,
        connections: DeviceConnections,
        endpoints: Vec<String>,
    ) -> Result<Self, Error> {
        let handle = tokio::runtime::Handle::try_current().map_err(|source| {
            master_endpoint_err!(Internal, "no tokio runtime is running", source)
        })?;
        let path = admin_socket_path(data_dir);
        let (listener, bound) = {
            let _guard = handle.enter();
            Listener::bind(&path)?
        };
        let token = CancellationToken::new();
        let context = Arc::new(Context {
            runtime,
            connections,
            endpoints,
        });
        let task = handle.spawn(serve(listener, context, token.clone()));
        info!(path = %path.display(), "admin socket listening");
        Ok(Self {
            path,
            bound,
            token,
            task: Some(task),
        })
    }

    /// The socket path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Stops serving, joins every admin task and removes the socket file, unless another
    /// file took its place.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the socket file cannot be removed; the tasks are joined anyway.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn shutdown(mut self) -> Result<(), Error> {
        self.token.cancel();
        if let Some(task) = self.task.take()
            && let Err(error) = task.await
        {
            warn!(error = %error, "admin task failed");
        }
        channel::remove(&self.path, &self.bound)
    }
}

async fn serve(mut listener: Listener, context: Arc<Context>, token: CancellationToken) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            () = token.cancelled() => break,
            Some(_joined) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept(), if connections.len() < MAX_ADMIN_CONNECTIONS => match accepted {
                Ok(stream) => {
                    let exchange = exchange(stream, Arc::clone(&context));
                    connections.spawn(async move {
                        if tokio::time::timeout(EXCHANGE_DEADLINE, exchange).await.is_err() {
                            debug!("admin exchange timed out");
                        }
                    });
                }
                Err(error) => {
                    debug!(error = %error, "admin accept failed");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            },
        }
    }
    connections.shutdown().await;
}

async fn exchange(stream: impl AdminStream, context: Arc<Context>) {
    let (read, mut write) = tokio::io::split(stream);
    let mut line = String::new();
    let mut reader = BufReader::new(read.take(MAX_REQUEST));
    let answer = match reader.read_line(&mut line).await {
        Ok(_) => answer(line.trim_end_matches(['\r', '\n']), &context).await,
        Err(error) => {
            debug!(error = %error, "admin request not read");
            return;
        }
    };
    let mut bytes = answer.into_bytes();
    bytes.push(b'\n');
    if let Err(error) = write.write_all(&bytes).await {
        debug!(error = %error, "admin answer not written");
    }
    if let Err(error) = write.shutdown().await {
        debug!(error = %error, "admin stream not shut down");
    }
}

async fn answer(request: &str, context: &Context) -> String {
    let (command, arguments) = request.split_once(' ').unwrap_or((request, ""));
    match command {
        "create-invite" => invite::answer(arguments, &context.runtime, &context.endpoints).await,
        "revoke-device" => revoke::answer(arguments, &context.runtime, &context.connections).await,
        _ => String::from("err unsupported request"),
    }
}

/// Sends `request` to the admin channel at `socket` and reads its answer line, without
/// the line ending.
async fn round_trip(socket: &Path, request: String, deadline: Instant) -> Result<String, Error> {
    channel::check_address(socket)?;
    let exchange = async {
        let (read, mut write) = tokio::io::split(channel::connect(socket).await?);
        write
            .write_all(request.as_bytes())
            .await
            .map_err(|source| Error::io(source, "admin request not sent"))?;
        let mut line = String::new();
        BufReader::new(read.take(MAX_ANSWER))
            .read_line(&mut line)
            .await
            .map_err(|source| Error::io(source, "admin answer not read"))?;
        Ok::<_, Error>(line)
    };
    let mut line = tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), exchange)
        .await
        .map_err(|_elapsed| {
            master_endpoint_err!(Timeout, "admin socket did not answer in time")
        })??;
    line.truncate(line.trim_end_matches(['\r', '\n']).len());
    Ok(line)
}

/// The `Admin` error for an answer other than `ok …`.
fn refused(line: &str) -> Error {
    master_endpoint_err!(
        Admin,
        format!(
            "master refused: {}",
            line.strip_prefix("err ").unwrap_or("malformed answer")
        )
    )
}

#[cfg(test)]
mod value_tests {
    use super::*;

    #[test]
    fn invite_link_borrows_and_converts_to_uri() {
        let link = InviteLink(String::from("hn-code://pair?code=secret"));
        assert_eq!(link.as_ref(), "hn-code://pair?code=secret");
        let uri: String = link.into();
        assert_eq!(uri, "hn-code://pair?code=secret");
    }
}
