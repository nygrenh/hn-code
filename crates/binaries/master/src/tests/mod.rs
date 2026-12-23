//! Unit tests of the master binary internals; the end-to-end runs are in `tests/master`.
#![expect(
    unused_imports,
    reason = "convention prelude import; the test modules use their own imports"
)]
use crate::prelude::*;

mod args;
mod config;
#[cfg(unix)]
mod environments;
mod providers;
mod tuning;
