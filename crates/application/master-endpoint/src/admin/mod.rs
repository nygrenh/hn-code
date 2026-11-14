//! The local admin socket (decision E-P3-1): `admin.sock` in the data directory, mode 0600,
//! accepting only `CreateInvite`, and the `tau://pair?…` invite link.
//!
//! Wire format, one line each way (at most 1 KiB request, 2 KiB answer):
//! `create-invite <ttl_s> <label, percent-encoded>` is answered with `ok <uri>` or
//! `err <reason>`. The answer carries the one-time code; it is never logged.
use crate::prelude::*;

use std::{
    fmt,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use catalog::{Actor, InviteLabel, InviteTtl};
use master_runtime::{CreateInvite, InviteCreated, MasterRuntime};
use observe_base::tracing::{debug, info, warn};
use runtime_base::CancellationToken;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    task::{JoinHandle, JoinSet},
};

/// The socket's file name inside the master data directory.
pub const ADMIN_SOCKET_NAME: &str = "admin.sock";
/// Longest request line.
const MAX_REQUEST: u64 = 1_024;
/// Longest answer line.
const MAX_ANSWER: u64 = 2_048;
/// One admin exchange.
const EXCHANGE_DEADLINE: Duration = Duration::from_secs(10);
/// Concurrent admin connections.
const MAX_ADMIN_CONNECTIONS: usize = 4;

/// Longest Unix socket path the platform's `sun_path` holds, without its NUL.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
const MAX_SOCKET_PATH: usize = 103;
/// Longest Unix socket path the platform's `sun_path` holds, without its NUL.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
const MAX_SOCKET_PATH: usize = 107;

/// `<data_dir>/admin.sock`.
pub fn admin_socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join(ADMIN_SOCKET_NAME)
}

/// Refuses a socket path the platform cannot bind or connect to.
fn check_socket_path(path: &Path) -> Result<(), Error> {
    if path.as_os_str().len() > MAX_SOCKET_PATH {
        return Err(master_endpoint_err!(
            Invalid {
                field: "admin_socket"
            },
            format!(
                "admin socket path is longer than {MAX_SOCKET_PATH} bytes; use a shorter data directory"
            )
        ));
    }
    Ok(())
}

/// A `tau://pair?…` invite link. It carries the one-time code, so `Debug` redacts it.
#[derive(Clone, Eq, PartialEq)]
pub struct InviteLink(String);

impl fmt::Debug for InviteLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("InviteLink(<redacted>)")
    }
}

impl InviteLink {
    /// The URI, in the format the `tau` CLI's invite parser reads.
    pub fn as_uri(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for InviteLink {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<InviteLink> for String {
    fn from(value: InviteLink) -> Self {
        value.0
    }
}

/// Builds the invite link of a first-run `create_invite`; `None` for a replay, which has
/// no code.
pub fn invite_link(created: &InviteCreated, endpoints: &[String]) -> Option<InviteLink> {
    let code = created.code.as_ref()?;
    let parts = created.invite.parts();
    let mut uri = format!(
        "tau://pair?key={}&invite={}&code={}",
        hex(&created.master_static_pub),
        parts.invite_id,
        hex(code.as_bytes()),
    );
    for endpoint in endpoints {
        uri.push_str("&endpoint=");
        uri.push_str(&percent_encode(endpoint));
    }
    if !parts.label.as_str().is_empty() {
        uri.push_str("&label=");
        uri.push_str(&percent_encode(parts.label.as_str()));
    }
    uri.push_str("&master=");
    uri.push_str(&hex(created.master_id.as_bytes()));
    Some(InviteLink(uri))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let high = char::from(rest.next()?).to_digit(16)?;
            let low = char::from(rest.next()?).to_digit(16)?;
            bytes.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

/// The served admin socket. [`Self::shutdown`] stops it and removes the socket file.
pub struct AdminSocket {
    path: PathBuf,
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

impl AdminSocket {
    /// Binds `<data_dir>/admin.sock` with mode 0600, replacing a stale socket file, and
    /// serves invites created as the master with `endpoints` in their links.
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
        endpoints: Vec<String>,
    ) -> Result<Self, Error> {
        let handle = tokio::runtime::Handle::try_current().map_err(|source| {
            master_endpoint_err!(Internal, "no tokio runtime is running", source)
        })?;
        let path = admin_socket_path(data_dir);
        check_socket_path(&path)?;
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_socket() => {
                std::fs::remove_file(&path)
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
        let listener = {
            let _guard = handle.enter();
            UnixListener::bind(&path)
                .map_err(|source| Error::io(source, "admin socket not bound"))?
        };
        if let Err(error) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        {
            if let Err(removed) = std::fs::remove_file(&path) {
                debug!(error = %removed, "admin socket not removed");
            }
            return Err(Error::io(error, "admin socket mode not set"));
        }
        let token = CancellationToken::new();
        let task = handle.spawn(serve(listener, runtime, endpoints, token.clone()));
        info!(path = %path.display(), "admin socket listening");
        Ok(Self {
            path,
            token,
            task: Some(task),
        })
    }

    /// The socket path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Stops serving, joins every admin task and removes the socket file.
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
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::io(error, "admin socket not removed")),
        }
    }
}

async fn serve(
    listener: UnixListener,
    runtime: Arc<MasterRuntime>,
    endpoints: Vec<String>,
    token: CancellationToken,
) {
    let endpoints = Arc::new(endpoints);
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            () = token.cancelled() => break,
            Some(_joined) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept(), if connections.len() < MAX_ADMIN_CONNECTIONS => match accepted {
                Ok((stream, _)) => {
                    let exchange = exchange(stream, Arc::clone(&runtime), Arc::clone(&endpoints));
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

async fn exchange(stream: UnixStream, runtime: Arc<MasterRuntime>, endpoints: Arc<Vec<String>>) {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    let mut reader = BufReader::new(read.take(MAX_REQUEST));
    let answer = match reader.read_line(&mut line).await {
        Ok(_) => answer(line.trim_end_matches(['\r', '\n']), &runtime, &endpoints).await,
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

async fn answer(request: &str, runtime: &MasterRuntime, endpoints: &[String]) -> String {
    let mut words = request.splitn(3, ' ');
    let (Some("create-invite"), Some(ttl), label) = (words.next(), words.next(), words.next())
    else {
        return String::from("err unsupported request");
    };
    let Some(command) = invite_command(ttl, label.unwrap_or_default()) else {
        return String::from("err invalid request");
    };
    match runtime.create_invite(command, Actor::Master, None).await {
        Ok(outcome) => match invite_link(&outcome.value, endpoints) {
            Some(link) => format!("ok {}", link.as_uri()),
            None => String::from("err invite has no code"),
        },
        Err(error) => {
            warn!(error = %error, "admin invite not created");
            match error.kind() {
                master_runtime::ErrorKind::Catalog {
                    kind: catalog::ErrorKind::LimitExceeded { .. },
                } => String::from("err too many active invites"),
                _ => String::from("err invite not created"),
            }
        }
    }
}

fn invite_command(ttl: &str, label: &str) -> Option<CreateInvite> {
    let seconds: u32 = ttl.parse().ok()?;
    if !(protocol::MIN_INVITE_TTL_S..=protocol::MAX_INVITE_TTL_S).contains(&seconds) {
        return None;
    }
    Some(CreateInvite {
        label: InviteLabel::try_from(percent_decode(label)?.as_str()).ok()?,
        ttl: InviteTtl::try_from(Duration::from_secs(u64::from(seconds))).ok()?,
    })
}

/// Asks a running master for an invite over its admin socket (`tau-master invite`).
///
/// # Errors
///
/// [`ErrorKind::Io`] when the socket cannot be reached (no master is running),
/// [`ErrorKind::Timeout`] at `deadline`, [`ErrorKind::Admin`] when the master refused,
/// [`ErrorKind::Invalid`] for a label over 64 bytes, a ttl outside 60..=900 s, or an
/// `admin_socket` path too long for the platform. Nothing is created on error.
///
/// # Cancellation
///
/// Dropping the future closes the socket; an invite the master already created stays
/// open until it expires.
///
/// # Panics
///
/// Never panics.
pub async fn request_invite(
    socket: &Path,
    label: &str,
    ttl: Duration,
    deadline: Instant,
) -> Result<InviteLink, Error> {
    if label.len() > protocol::MAX_NAME {
        return Err(Error::invalid_field("label"));
    }
    let seconds = u32::try_from(ttl.as_secs()).map_err(|_overflow| Error::invalid_field("ttl"))?;
    if !(protocol::MIN_INVITE_TTL_S..=protocol::MAX_INVITE_TTL_S).contains(&seconds) {
        return Err(Error::invalid_field("ttl"));
    }
    check_socket_path(socket)?;
    let request = format!("create-invite {seconds} {}\n", percent_encode(label));
    let exchange = async {
        let stream = UnixStream::connect(socket)
            .await
            .map_err(|source| Error::io(source, "admin socket not reachable"))?;
        let (read, mut write) = stream.into_split();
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
    let line = tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), exchange)
        .await
        .map_err(|_elapsed| {
            master_endpoint_err!(Timeout, "admin socket did not answer in time")
        })??;
    let line = line.trim_end_matches(['\r', '\n']);
    match line.strip_prefix("ok ") {
        Some(uri) if uri.starts_with("tau://pair?") => Ok(InviteLink(uri.to_owned())),
        _ => Err(master_endpoint_err!(
            Admin,
            format!(
                "master refused: {}",
                line.strip_prefix("err ").unwrap_or("malformed answer")
            )
        )),
    }
}

#[cfg(test)]
mod value_tests {
    use super::*;

    #[test]
    fn invite_link_borrows_and_converts_to_uri() {
        let link = InviteLink(String::from("tau://pair?code=secret"));
        assert_eq!(link.as_ref(), "tau://pair?code=secret");
        let uri: String = link.into();
        assert_eq!(uri, "tau://pair?code=secret");
    }
}
