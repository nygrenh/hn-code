//! Unit tests of the master binary internals; the end-to-end runs are in `tests/master`.
#![expect(
    unused_imports,
    reason = "convention prelude import; the test modules use their own imports"
)]
use crate::prelude::*;

mod config;
mod providers;
mod tuning;
