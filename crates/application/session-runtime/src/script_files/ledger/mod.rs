//! The bounded record of what one script has read.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Mutex, PoisonError},
};

use agent::{FileVersion, ReadLedger};
use folder::WorkspacePath;

/// Files one script is remembered to have read.
const MAX_FILES: usize = 10_000;

/// The versions a script saw last, oldest forgotten first.
#[derive(Debug, Default)]
pub(crate) struct SeenFiles {
    state: Mutex<Seen>,
}

#[derive(Debug, Default)]
struct Seen {
    versions: HashMap<WorkspacePath, (u64, FileVersion)>,
    /// The paths by when they were recorded.
    order: BTreeMap<u64, WorkspacePath>,
    next: u64,
}

impl ReadLedger for SeenFiles {
    fn record(&self, path: &WorkspacePath, version: FileVersion) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = &mut *guard;
        let at = seen.next;
        seen.next += 1;
        if let Some((before, _)) = seen.versions.insert(path.clone(), (at, version)) {
            seen.order.remove(&before);
        }
        seen.order.insert(at, path.clone());
        if seen.versions.len() > MAX_FILES
            && let Some((_, oldest)) = seen.order.pop_first()
        {
            seen.versions.remove(&oldest);
        }
    }

    fn last(&self, path: &WorkspacePath) -> Option<FileVersion> {
        let seen = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        seen.versions.get(path).map(|(_, version)| *version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use folder::FileStamp;

    fn path(index: usize) -> WorkspacePath {
        WorkspacePath::new(format!("f{index}")).expect("path")
    }

    #[test]
    fn the_file_recorded_longest_ago_is_forgotten_first() {
        let metadata = std::fs::metadata(std::env::temp_dir()).expect("metadata");
        let version = FileVersion::stamped(FileStamp::from(&metadata));
        let seen = SeenFiles::default();
        for index in 0..MAX_FILES {
            seen.record(&path(index), version);
        }
        assert_eq!(seen.last(&path(0)), Some(version));
        seen.record(&path(0), version);
        seen.record(&path(MAX_FILES), version);
        assert!(seen.last(&path(0)).is_some(), "its last read counts");
        assert!(seen.last(&path(1)).is_none());
        assert!(seen.last(&path(MAX_FILES)).is_some());
        let state = seen.state.lock().expect("state");
        assert_eq!(state.versions.len(), MAX_FILES);
        assert_eq!(state.order.len(), MAX_FILES);
    }
}
