//! The room scripts have in the scratch folder.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::{Mutex, PoisonError};

use agent::FileError;
use folder::{OperationControl, ScratchFolder};

use super::{ScriptFileLimits, text};

/// How large scratch is, as far as scripts know.
///
/// Commands write there too, so the total is measured when it is first needed, and again
/// before a write is refused.
#[derive(Debug, Default)]
pub(super) struct Space {
    used: Mutex<Option<u64>>,
}

impl Space {
    /// Runs `write`, which makes one file of `before` bytes one of `after` bytes, if there is
    /// room. Blocking; writes run one at a time so that none takes the room of another.
    pub(super) fn write<T>(
        &self,
        folder: &ScratchFolder,
        limits: &ScriptFileLimits,
        control: &OperationControl,
        (before, after): (u64, u64),
        write: impl FnOnce() -> Result<T, FileError>,
    ) -> Result<T, FileError> {
        let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        let growth = after.saturating_sub(before);
        let failed = |error| text::failed("SCRATCH", false, limits, error);
        let fits = |used: u64| used.saturating_add(growth) <= limits.scratch_bytes;
        let mut total = match *used {
            Some(used) => used,
            None => folder.size(control).map_err(failed)?,
        };
        if growth > 0 && !fits(total) {
            total = folder.size(control).map_err(failed)?;
            *used = Some(total);
            if !fits(total) {
                return Err(text::quota(limits.scratch_bytes));
            }
        }
        let free = folder::free_bytes(folder.path()).map_err(failed)?;
        if free.is_some_and(|free| free < limits.free_bytes.saturating_add(growth)) {
            return Err(text::low_disk(limits.free_bytes));
        }
        // A failed write may have left a part, so it is measured again.
        *used = None;
        let written = write()?;
        *used = Some(total.saturating_sub(before).saturating_add(after));
        Ok(written)
    }
}
