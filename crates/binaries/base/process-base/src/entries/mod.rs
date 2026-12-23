//! What hn-code keeps at the top of the master data and client config directories.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::ffi::OsStr;

/// How much a known file or directory says about the directory that holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KnownEntry {
    /// Only hn-code makes it, so the directory is one of hn-code's.
    Marker,
    /// hn-code makes it too, but its name proves nothing.
    Other,
}

const MASTER_MARKERS: &[&str] = &["master.db", "master.toml", "master.lock"];
const MASTER_OTHERS: &[&str] = &[
    "master.db-wal",
    "master.db-shm",
    "master.db-journal",
    "master.toml.tmp",
    "master.addr",
    "stop.request",
    "admin.sock",
    "keys",
    "sessions",
    "environments",
    "script-host",
    "tmp",
    "trash",
    "quarantine",
    "logs",
    ".DS_Store",
];
/// Left by a master that died while it checked who owns the directory.
const MASTER_PREFIX: &str = ".uid-probe-";

const CLIENT_MARKERS: &[&str] = &[
    "client.db",
    "client.db.lock",
    "gui-state.json",
    "gui-logo.json",
];
const CLIENT_OTHERS: &[&str] = &[
    "client.db-wal",
    "client.db-shm",
    "client.db-journal",
    // Left by an interrupted rebuild of a damaged database.
    "client.db.rebuild",
    "client.db.rebuild-wal",
    "client.db.rebuild-shm",
    "client.db.rebuild-journal",
    "keys",
    "logs",
    ".DS_Store",
];
/// Left by an interrupted save of the GUI state.
const CLIENT_PREFIX: &str = ".hn-code-gui-state.";

/// Looks up a name at the top of a master data directory; `None` is not hn-code's.
#[must_use]
pub fn master_data_entry(name: &OsStr) -> Option<KnownEntry> {
    known(name, MASTER_MARKERS, MASTER_OTHERS, MASTER_PREFIX)
}

/// Looks up a name at the top of a client config directory; `None` is not hn-code's.
#[must_use]
pub fn client_config_entry(name: &OsStr) -> Option<KnownEntry> {
    known(name, CLIENT_MARKERS, CLIENT_OTHERS, CLIENT_PREFIX)
}

fn known(name: &OsStr, markers: &[&str], others: &[&str], prefix: &str) -> Option<KnownEntry> {
    let name = name.to_str()?;
    if markers.contains(&name) {
        Some(KnownEntry::Marker)
    } else if others.contains(&name) || name.starts_with(prefix) {
        Some(KnownEntry::Other)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_directory_knows_its_own_names_only() {
        let master = |name: &str| master_data_entry(OsStr::new(name));
        let client = |name: &str| client_config_entry(OsStr::new(name));
        assert_eq!(master("master.lock"), Some(KnownEntry::Marker));
        assert_eq!(master(".uid-probe-17"), Some(KnownEntry::Other));
        assert_eq!(master("client.db"), None);
        assert_eq!(client("client.db"), Some(KnownEntry::Marker));
        assert_eq!(client("client.db.rebuild-wal"), Some(KnownEntry::Other));
        assert_eq!(client("environments"), None);
        assert_eq!(client("notes.txt"), None);
    }
}
