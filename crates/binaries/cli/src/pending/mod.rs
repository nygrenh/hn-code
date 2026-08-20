use crate::prelude::*;

use id_base::{CommandIdentity, Id};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const FORMAT_VERSION: u8 = 1;
const MAX_RECORD_SIZE: u64 = 4_096;
static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A private, durable record for the one command whose outcome may be unknown.
///
/// The record stores only a request UUID and a command digest; message and
/// checkpoint text are never persisted here. Filesystem work runs inside
/// Tokio's `block_in_place` boundary. Once polled, each public operation has no
/// cancellation point and returns only after its filesystem mutation reaches a
/// terminal result, so dropping a caller cannot detach state-affecting work.
#[derive(Clone, Debug)]
pub(crate) struct PendingStore {
    path: PathBuf,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PendingRecord {
    version: u8,
    request_id: String,
    command_identity: String,
}

impl PendingStore {
    pub(crate) fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Returns the durable request ID for `identity`, creating it atomically.
    ///
    /// An existing equivalent record is reused after restart. A different
    /// command or explicit request ID is rejected so an uncertain command can
    /// never be silently replaced. No input text is written to disk.
    pub(crate) async fn acquire(
        &self,
        identity: CommandIdentity,
        explicit: Option<RequestId>,
    ) -> Result<RequestId, Error> {
        tokio::task::block_in_place(|| self.acquire_blocking(identity, explicit))
    }

    /// Clears a successfully correlated and committed command record.
    ///
    /// A mismatched record is rejected and retained. An already absent record
    /// is successful, allowing concurrent equivalent invocations to both
    /// finish after one removes their shared record. Once polled, this method
    /// has no cancellation point and completes its filesystem work inline.
    pub(crate) async fn clear(
        &self,
        request_id: RequestId,
        identity: CommandIdentity,
    ) -> Result<(), Error> {
        tokio::task::block_in_place(|| self.clear_blocking(request_id, identity))
    }

    /// Removes whatever record is present, regardless of identity.
    ///
    /// Returns whether a record was actually present and removed. Unlike
    /// [`Self::clear`], this does not require knowing the record's identity
    /// or request id, so it can reconcile a record left behind by a process
    /// that never got the chance to `clear` it itself. Only safe to call
    /// against a store no other process can still be legitimately using.
    pub(crate) async fn clear_stale(&self) -> Result<bool, Error> {
        tokio::task::block_in_place(|| self.clear_stale_blocking())
    }

    fn clear_stale_blocking(&self) -> Result<bool, Error> {
        match fs::remove_file(&self.path) {
            Ok(()) => sync_parent(&self.path).map(|()| true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(cli_err!(Pending, "failed to clear pending command", error,)),
        }
    }

    fn acquire_blocking(
        &self,
        identity: CommandIdentity,
        explicit: Option<RequestId>,
    ) -> Result<RequestId, Error> {
        if let Some(record) = self.read_record()? {
            let stored_id = parse_request_id(&record.request_id)?;
            let stored_identity = parse_identity(&record.command_identity)?;
            if stored_identity != identity {
                return Err(cli_err!(
                    Pending,
                    "another command has an uncertain outcome; retry that command first"
                ));
            }
            if let Some(explicit) = explicit
                && explicit != stored_id
            {
                return Err(cli_err!(
                    Pending,
                    "explicit request id does not match the pending command"
                ));
            }
            return Ok(stored_id);
        }

        let request_id = match explicit {
            Some(request_id) => request_id,
            None => RequestId::new().map_err(crate::id_error)?,
        };
        let record = PendingRecord {
            version: FORMAT_VERSION,
            request_id: request_id.to_string(),
            command_identity: identity.to_string(),
        };
        if self.write_record(&record)? {
            return Ok(request_id);
        }
        let installed = self.read_record()?.ok_or_else(|| {
            cli_err!(
                Pending,
                "pending command changed during concurrent creation"
            )
        })?;
        let installed_id = parse_request_id(&installed.request_id)?;
        if parse_identity(&installed.command_identity)? != identity
            || explicit.is_some_and(|explicit| explicit != installed_id)
        {
            return Err(cli_err!(
                Pending,
                "another command has an uncertain outcome; retry that command first"
            ));
        }
        Ok(installed_id)
    }

    fn clear_blocking(
        &self,
        request_id: RequestId,
        identity: CommandIdentity,
    ) -> Result<(), Error> {
        let Some(record) = self.read_record()? else {
            return Ok(());
        };
        if parse_request_id(&record.request_id)? != request_id
            || parse_identity(&record.command_identity)? != identity
        {
            return Err(cli_err!(
                Pending,
                "pending command record changed unexpectedly"
            ));
        }
        fs::remove_file(&self.path)
            .map_err(|error| cli_err!(Pending, "failed to clear pending command", error,))?;
        sync_parent(&self.path)
    }

    fn read_record(&self) -> Result<Option<PendingRecord>, Error> {
        let metadata = match fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(cli_err!(
                    Pending,
                    "failed to inspect pending command",
                    error,
                ));
            }
        };
        if !metadata.file_type().is_file() || metadata.len() > MAX_RECORD_SIZE {
            return Err(cli_err!(Pending, "pending command record is invalid"));
        }
        validate_private_permissions(&metadata)?;
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        File::open(&self.path)
            .and_then(|file| {
                file.take(MAX_RECORD_SIZE + 1).read_to_end(&mut bytes)?;
                Ok(())
            })
            .map_err(|error| cli_err!(Pending, "failed to read pending command", error,))?;
        if bytes.len() as u64 > MAX_RECORD_SIZE {
            return Err(cli_err!(Pending, "pending command record is invalid"));
        }
        let record: PendingRecord = serde_json::from_slice(&bytes)
            .map_err(|error| cli_err!(Pending, "pending command record is corrupt", error,))?;
        if record.version != FORMAT_VERSION {
            return Err(cli_err!(Pending, "pending command version is unsupported"));
        }
        Ok(Some(record))
    }

    fn write_record(&self, record: &PendingRecord) -> Result<bool, Error> {
        let parent = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let parent_existed = parent.exists();
        fs::create_dir_all(parent)
            .map_err(|error| cli_err!(Pending, "failed to create pending directory", error,))?;
        if !parent_existed {
            set_private_directory_permissions(parent)?;
        }
        let bytes = serde_json::to_vec(record)
            .map_err(|error| cli_err!(Pending, "failed to encode pending command", error,))?;
        if bytes.len() as u64 > MAX_RECORD_SIZE {
            return Err(cli_err!(Pending, "pending command record is too large"));
        }
        let file_name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| cli_err!(Pending, "pending command path is invalid"))?;
        let counter = TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(
            ".{file_name}.{}.{}.{counter}.tmp",
            std::process::id(),
            record.request_id
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        set_private_file_options(&mut options);
        let write_result = (|| {
            let mut file = options.open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            match fs::hard_link(&temporary, &self.path) {
                Ok(()) => {
                    fs::remove_file(&temporary)?;
                    sync_directory(parent)?;
                    Ok(true)
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    fs::remove_file(&temporary)?;
                    Ok(false)
                }
                Err(error) => Err(error),
            }
        })();
        if write_result.is_err() {
            let _cleanup_result = fs::remove_file(&temporary);
        }
        write_result.map_err(|error| cli_err!(Pending, "failed to persist pending command", error,))
    }
}

fn parse_request_id(value: &str) -> Result<RequestId, Error> {
    let id = Id::parse(value)
        .map_err(|error| cli_err!(Pending, "pending request id is invalid", error,))?;
    if id == Id::nil() {
        return Err(cli_err!(Pending, "pending request id is invalid"));
    }
    Ok(RequestId::from_uuid(id))
}

fn parse_identity(value: &str) -> Result<CommandIdentity, Error> {
    if value.len() != 64 {
        return Err(cli_err!(Pending, "pending command digest is invalid"));
    }
    let mut bytes = [0_u8; 32];
    for (index, pair) in value.as_bytes().chunks_exact(2).enumerate() {
        let high = pair
            .first()
            .copied()
            .and_then(hex_digit)
            .ok_or_else(|| cli_err!(Pending, "pending command digest is invalid"))?;
        let low = pair
            .get(1)
            .copied()
            .and_then(hex_digit)
            .ok_or_else(|| cli_err!(Pending, "pending command digest is invalid"))?;
        if let Some(byte) = bytes.get_mut(index) {
            *byte = (high << 4) | low;
        }
    }
    Ok(CommandIdentity::from_bytes(bytes))
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn sync_parent(path: &Path) -> Result<(), Error> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    sync_directory(parent)
        .map_err(|error| cli_err!(Pending, "failed to sync pending directory", error,))
}

fn sync_directory(path: &Path) -> std::io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(unix)]
fn set_private_file_options(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
}

#[cfg(not(unix))]
fn set_private_file_options(_options: &mut OpenOptions) {}

#[cfg(unix)]
fn set_private_directory_permissions(path: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|error| cli_err!(Pending, "failed to protect pending directory", error,))
}

#[cfg(not(unix))]
fn set_private_directory_permissions(_path: &Path) -> Result<(), Error> {
    Ok(())
}

#[cfg(unix)]
fn validate_private_permissions(metadata: &fs::Metadata) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(cli_err!(
            Pending,
            "pending command record permissions are too broad"
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn validate_private_permissions(_metadata: &fs::Metadata) -> Result<(), Error> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::Command;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let id = RequestId::new().unwrap();
            let path = std::env::temp_dir().join(format!("tau-cli-pending-{id}"));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn store(&self) -> PendingStore {
            PendingStore::new(self.0.join("pending.json"))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _cleanup_result = fs::remove_dir_all(&self.0);
        }
    }

    fn identity(content: &str) -> CommandIdentity {
        Command::AppendMessage {
            request_id: Id::nil(),
            session_id: Id::from_u128(7),
            content: content.to_owned(),
        }
        .identity()
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn reuses_the_same_id_after_restart_without_storing_input() {
        let fixture = Fixture::new();
        let first = fixture
            .store()
            .acquire(identity("secret"), None)
            .await
            .unwrap();
        let reopened = fixture
            .store()
            .acquire(identity("secret"), None)
            .await
            .unwrap();
        assert_eq!(first, reopened);
        let bytes = fs::read(fixture.0.join("pending.json")).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("secret"));
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn cancellation_or_uncertain_transport_keeps_id_until_correlated_clear() {
        let fixture = Fixture::new();
        let store = fixture.store();
        let command = identity("hello");
        let request_id = store.acquire(command, None).await.unwrap();
        let retried = store.acquire(command, None).await.unwrap();
        assert_eq!(request_id, retried);
        store.clear(request_id, command).await.unwrap();
        assert!(!fixture.0.join("pending.json").exists());
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn concurrent_equivalent_commands_converge_on_one_request_id() {
        let fixture = Fixture::new();
        let first_store = fixture.store();
        let second_store = fixture.store();
        let command = identity("hello");
        let (first, second) = tokio::join!(
            first_store.acquire(command, None),
            second_store.acquire(command, None)
        );
        assert_eq!(first.unwrap(), second.unwrap());
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn concurrent_equivalent_successes_can_both_clear_the_shared_record() {
        let fixture = Fixture::new();
        let first_store = fixture.store();
        let second_store = fixture.store();
        let command = identity("hello");
        let request_id = first_store.acquire(command, None).await.unwrap();
        assert_eq!(
            second_store.acquire(command, None).await.unwrap(),
            request_id
        );

        first_store.clear(request_id, command).await.unwrap();
        second_store.clear(request_id, command).await.unwrap();
        assert!(!fixture.0.join("pending.json").exists());
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn pending_mutations_finish_without_a_detached_join_handle() {
        let fixture = Fixture::new();
        let store = fixture.store();
        let command = identity("hello");
        let request_id = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            store.acquire(command, None),
        )
        .await
        .unwrap()
        .unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            store.clear(request_id, command),
        )
        .await
        .unwrap()
        .unwrap();
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn rejects_changed_input_and_explicit_id_against_pending_record() {
        let fixture = Fixture::new();
        let store = fixture.store();
        let request_id = store.acquire(identity("first"), None).await.unwrap();
        assert_eq!(
            store
                .acquire(identity("changed"), None)
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::Pending
        );
        assert_eq!(
            store
                .acquire(identity("first"), Some(RequestId::new().unwrap()))
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::Pending
        );
        assert_eq!(
            store
                .acquire(identity("first"), Some(request_id))
                .await
                .unwrap(),
            request_id
        );
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn rejects_corrupt_records() {
        let fixture = Fixture::new();
        let path = fixture.0.join("pending.json");
        fs::write(&path, b"not json").unwrap();
        set_test_file_permissions(&path, 0o600);
        assert_eq!(
            fixture
                .store()
                .acquire(identity("hello"), None)
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::Pending
        );
    }

    #[cfg(unix)]
    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn rejects_overly_broad_record_permissions() {
        let fixture = Fixture::new();
        let store = fixture.store();
        store.acquire(identity("hello"), None).await.unwrap();
        let path = fixture.0.join("pending.json");
        set_test_file_permissions(&path, 0o644);
        assert_eq!(
            store
                .acquire(identity("hello"), None)
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::Pending
        );
    }

    #[runtime_base::tokio::test(flavor = "multi_thread")]
    async fn clear_stale_removes_any_record_and_is_a_no_op_when_absent() {
        let fixture = Fixture::new();
        let store = fixture.store();
        assert!(!store.clear_stale().await.unwrap());
        assert!(!fixture.0.join("pending.json").exists());

        store.acquire(identity("hello"), None).await.unwrap();
        assert!(fixture.0.join("pending.json").exists());
        assert!(store.clear_stale().await.unwrap());
        assert!(!fixture.0.join("pending.json").exists());
    }

    #[cfg(unix)]
    fn set_test_file_permissions(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(not(unix))]
    fn set_test_file_permissions(_path: &Path, _mode: u32) {}
}
