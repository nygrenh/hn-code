//! Which version of each project file a branch has seen, from one script to the next.
use crate::prelude::*;

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Mutex, PoisonError},
};

use agent::{ReadLedger, Sighting, Standing};
use event_records::{BoundedText, BoundedVec, SeenFile, SeenVersion};
use folder::WorkspacePath;
use session::re_exports::BlobDigest;

use super::tree::slashed;

/// Files a branch is remembered to have seen, as many as its record holds.
const MAX_FILES: usize = 10_000;

/// The versions a branch saw, oldest forgotten first.
#[derive(Debug)]
pub(crate) struct SeenFiles {
    state: Mutex<Seen>,
}

#[derive(Debug)]
struct Seen {
    versions: HashMap<WorkspacePath, (u64, SeenVersion)>,
    /// The paths by when they were recorded.
    order: BTreeMap<u64, WorkspacePath>,
    next: u64,
    /// Whether a file that is not listed was certainly never seen.
    complete: bool,
    /// Whether anything differs from what the branch has stored.
    changed: bool,
}

impl Default for SeenFiles {
    fn default() -> Self {
        Self {
            state: Mutex::new(Seen {
                versions: HashMap::new(),
                order: BTreeMap::new(),
                next: 0,
                complete: true,
                changed: false,
            }),
        }
    }
}

impl SeenFiles {
    /// Continues from what earlier scripts of the branch stored. After one that was cut off,
    /// `lost`, the list may miss files.
    ///
    /// # Errors
    ///
    /// `Internal` when a stored path is not valid.
    pub(crate) fn restore(
        stored: Option<&event_records::SeenFiles>,
        lost: bool,
    ) -> Result<Self, Error> {
        let mut seen = Self::default();
        let state = seen.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        state.complete = !lost;
        if let Some(stored) = stored {
            state.complete &= stored.complete;
            for file in &stored.files {
                let path = WorkspacePath::new(file.path.as_str())
                    .map_err(|error| session_runtime_err!(Internal, "invalid seen file", error))?;
                state.put(&path, file.version);
            }
        }
        state.changed = false;
        Ok(seen)
    }

    /// What the branch has to store now; `None` when it already has it.
    ///
    /// # Errors
    ///
    /// `Internal` when the list does not fit its record.
    pub(crate) fn unsaved(&self) -> Result<Option<event_records::SeenFiles>, Error> {
        let seen = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !seen.changed {
            return Ok(None);
        }
        let mut complete = seen.complete;
        let mut files = Vec::with_capacity(seen.order.len());
        for path in seen.order.values() {
            let shown = path.as_path().to_str().map(|_| slashed(path.as_path()));
            let shown = shown.and_then(|path| BoundedText::new(path).ok());
            match (shown, seen.versions.get(path)) {
                (Some(path), Some((_, version))) => files.push(SeenFile {
                    path,
                    version: *version,
                }),
                // A path that cannot be stored is as good as forgotten.
                _ => complete = false,
            }
        }
        let files = BoundedVec::new(files)
            .map_err(|error| session_runtime_err!(Internal, "too many seen files", error))?;
        Ok(Some(event_records::SeenFiles { complete, files }))
    }
}

impl Seen {
    /// The version `sighting` leaves known of a file; `None` when it adds nothing.
    fn after(&self, known: Option<SeenVersion>, sighting: Sighting) -> Option<SeenVersion> {
        let first = known.is_none() && self.complete;
        match sighting {
            Sighting::Whole(version) => Some(SeenVersion::Known(version)),
            Sighting::Part(version) if first => {
                Some(version.map_or(SeenVersion::Unknown, SeenVersion::Known))
            }
            Sighting::Edit { from, to } if first || known == Some(SeenVersion::Known(from)) => {
                Some(SeenVersion::Known(to))
            }
            Sighting::Part(_) | Sighting::Edit { .. } => None,
        }
    }

    fn put(&mut self, path: &WorkspacePath, version: SeenVersion) {
        let at = self.next;
        self.next += 1;
        let before = self.versions.insert(path.clone(), (at, version));
        if let Some((before, _)) = before {
            self.order.remove(&before);
        }
        self.changed |= before.is_none_or(|(_, before)| before != version);
        self.order.insert(at, path.clone());
        if self.versions.len() > MAX_FILES
            && let Some((_, oldest)) = self.order.pop_first()
        {
            self.versions.remove(&oldest);
            self.complete = false;
        }
    }
}

impl ReadLedger for SeenFiles {
    fn record(&self, path: &WorkspacePath, sighting: Sighting) {
        let mut seen = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let known = seen.versions.get(path).map(|(_, version)| *version);
        if let Some(version) = seen.after(known, sighting) {
            seen.put(path, version);
        }
    }

    fn compare(&self, path: &WorkspacePath, present: &BlobDigest) -> Standing {
        let seen = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match seen.versions.get(path) {
            Some((_, SeenVersion::Known(version))) if version == present => Standing::Current,
            Some((_, SeenVersion::Known(_))) => Standing::Changed,
            Some((_, SeenVersion::Unknown)) => Standing::Unknown,
            None if seen.complete => Standing::Unseen,
            None => Standing::Unknown,
        }
    }
}

#[cfg(test)]
mod tests;
