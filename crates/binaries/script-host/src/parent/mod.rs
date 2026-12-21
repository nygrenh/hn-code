//! Exits the isolated helper if its Unix parent disappears.
#![cfg_attr(
    unix,
    expect(
        unused_imports,
        reason = "convention prelude import; Unix wrapper only re-exports"
    )
)]
use crate::prelude::*;

#[cfg(unix)]
pub(crate) use unix::ParentWatch;
#[cfg(unix)]
mod unix;

#[cfg(windows)]
pub(crate) struct ParentWatch;

#[cfg(windows)]
impl ParentWatch {
    // The master owns the kill-on-close Job.
    pub(crate) fn start() -> Result<Self, Error> {
        Ok(Self)
    }
    pub(crate) fn finish(self) -> Result<(), Error> {
        Ok(())
    }
}
