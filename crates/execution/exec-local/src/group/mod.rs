//! Process-tree containment: a Unix process group or a Windows job object.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only selects the platform"
)]
use crate::prelude::*;

#[cfg(unix)]
pub(crate) use unix::ProcessGroup;
#[cfg(windows)]
pub(crate) use windows::ProcessGroup;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
