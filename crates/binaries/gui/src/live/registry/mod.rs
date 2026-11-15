//! The master registry file `tau masters add` writes, shared with the CLI.
//!
//! Same format and sidecar lock as the CLI's registry until P6 moves it into
//! `client.db`; it holds no secrets (device keys live in the key store).
use crate::prelude::*;

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use client_runtime::re_exports::MasterId;
use client_runtime::{MasterEntry, MasterKey, RegistryStore};
use serde_json::{Value, json};

/// The only file format this build reads.
const FORMAT: &str = "tau-cli-registry-1";
/// Largest registry file read, far above any real registry.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Maximum time to wait for another client process to finish its update.
const LOCK_WAIT: Duration = Duration::from_secs(5);
/// Delay between attempts to create the registry lock.
const LOCK_RETRY: Duration = Duration::from_millis(10);

/// Registry entries in one JSON file, rewritten atomically on every change.
/// Methods block on file I/O.
#[derive(Debug)]
pub(crate) struct FileRegistry {
    path: PathBuf,
    /// Serializes read-modify-write cycles within this process.
    write: Mutex<()>,
}

impl FileRegistry {
    /// A registry stored at `path`; nothing is read until the first call.
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            write: Mutex::new(()),
        }
    }

    /// Every entry; a missing file is an empty registry.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LocalStore`] when the file cannot be read or is not a
    /// valid registry; the message names the file.
    pub(crate) fn entries(&self) -> Result<Vec<MasterEntry>, Error> {
        let bytes = match read_bounded(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(self.failure("cannot be read", error)),
        };
        decode(&bytes).map_err(|reason| {
            gui_err!(
                LocalStore,
                format!(
                    "master registry {} is corrupt ({reason}); fix or remove it",
                    self.path.display()
                )
            )
        })
    }

    fn update(&self, change: impl FnOnce(&mut Vec<MasterEntry>)) -> Result<(), Error> {
        // The guard protects no data, so a poisoned lock is still usable.
        let _guard = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        create_private_dir(self.path.parent().unwrap_or_else(|| Path::new(".")))
            .map_err(|error| self.failure("cannot be written", error))?;
        let _lock = RegistryLock::acquire(&self.path)
            .map_err(|error| self.failure("cannot be locked", error))?;
        let mut entries = self.entries()?;
        change(&mut entries);
        let bytes = encode(&entries);
        write_atomically(&self.path, bytes.as_bytes())
            .map_err(|error| self.failure("cannot be written", error))
    }

    fn failure(&self, what: &str, error: std::io::Error) -> Error {
        gui_err!(
            LocalStore,
            format!("master registry {} {what}", self.path.display()),
            error
        )
    }
}

fn to_runtime(error: Error) -> client_runtime::Error {
    let message = error.message().to_owned();
    error_base::translate(error, client_runtime::ErrorKind::LocalStore, message)
}

impl RegistryStore for FileRegistry {
    fn load(&self) -> Result<Vec<MasterEntry>, client_runtime::Error> {
        self.entries().map_err(to_runtime)
    }

    fn save(&self, entry: &MasterEntry) -> Result<(), client_runtime::Error> {
        self.update(|entries| {
            entries.retain(|known| known.id() != entry.id());
            entries.push(entry.clone());
        })
        .map_err(to_runtime)
    }

    fn remove(&self, master: MasterId) -> Result<(), client_runtime::Error> {
        self.update(|entries| entries.retain(|known| known.id() != master))
            .map_err(to_runtime)
    }
}

fn encode(entries: &[MasterEntry]) -> String {
    let masters: Vec<Value> = entries
        .iter()
        .map(|entry| {
            json!({
                "key": serde_base::hex::encode(entry.key().as_bytes()),
                "label": entry.label(),
                "endpoints": entry.endpoints(),
                "auto_connect": entry.auto_connect(),
            })
        })
        .collect();
    let document = json!({ "format": FORMAT, "masters": masters });
    format!("{document:#}\n")
}

fn decode(bytes: &[u8]) -> Result<Vec<MasterEntry>, String> {
    let document: Value = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if document.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(format!("expected format {FORMAT}"));
    }
    let masters = document
        .get("masters")
        .and_then(Value::as_array)
        .ok_or("missing masters list")?;
    masters.iter().map(decode_entry).collect()
}

fn decode_entry(value: &Value) -> Result<MasterEntry, String> {
    let text = |field: &str| {
        value
            .get(field)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("missing {field}"))
    };
    let key = serde_base::hex::decode_array::<32>(text("key")?)
        .map_err(|_invalid| String::from("key is not 64 hex digits"))?;
    let endpoints = value
        .get("endpoints")
        .and_then(Value::as_array)
        .ok_or("missing endpoints")?
        .iter()
        .map(|endpoint| {
            endpoint
                .as_str()
                .map(str::to_owned)
                .ok_or("endpoint is not text")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let auto_connect = value
        .get("auto_connect")
        .and_then(Value::as_bool)
        .ok_or("missing auto_connect")?;
    Ok(
        MasterEntry::new(MasterKey::from_bytes(key), text("label")?, endpoints)
            .with_auto_connect(auto_connect),
    )
}

fn read_bounded(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_FILE_BYTES)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// A sidecar lock serialized by atomic creation; all registry writers use it.
struct RegistryLock {
    path: PathBuf,
    _file: fs::File,
}

impl RegistryLock {
    fn acquire(registry: &Path) -> std::io::Result<Self> {
        let file_name = registry
            .file_name()
            .map(OsStr::to_os_string)
            .unwrap_or_else(|| OsString::from("registry"));
        let mut lock_name = file_name;
        lock_name.push(".lock");
        let path = registry.with_file_name(lock_name);
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            match options.open(&path) {
                Ok(file) => return Ok(Self { path, _file: file }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if Instant::now() >= deadline {
                        return Err(error);
                    }
                    thread::sleep(LOCK_RETRY);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for RegistryLock {
    fn drop(&mut self) {
        match fs::remove_file(&self.path) {
            Ok(()) | Err(_) => {}
        }
    }
}

/// Writes a private temporary, syncs it and renames it over `path`.
fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        create_private_dir(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

/// Creates `dir` and missing parents, private to the user on Unix.
pub(crate) fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}
