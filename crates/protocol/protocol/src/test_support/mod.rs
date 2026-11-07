//! Per-kind maximal sample bodies shared by protocol and codec tests.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only declares submodules"
)]
use crate::prelude::*;

pub mod bodies;
pub mod samples;
pub mod server_bodies;
