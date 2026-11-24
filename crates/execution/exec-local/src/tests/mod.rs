//! Executor tests per platform.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only selects the platform"
)]
use crate::prelude::*;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
