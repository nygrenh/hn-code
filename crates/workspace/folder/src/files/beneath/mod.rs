//! Opens entries below a folder without following a link that was put there meanwhile.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::SystemTime;

use super::EntryKind;

#[cfg(not(unix))]
pub(super) use portable::{OpenFolder, describe, open_file};
#[cfg(unix)]
pub(super) use unix::{OpenFolder, describe, open_file};

#[cfg(not(unix))]
mod portable;
#[cfg(unix)]
mod unix;

/// What a listing tells about an entry.
#[derive(Clone, Copy, Debug)]
pub(super) struct Description {
    pub(super) kind: EntryKind,
    pub(super) size: u64,
    pub(super) modified: Option<SystemTime>,
}
