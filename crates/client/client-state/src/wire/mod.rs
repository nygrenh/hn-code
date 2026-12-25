//! Wire-to-view conversion, in one place per direction (S3-2 §9.3).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only declares submodules"
)]
use crate::prelude::*;

pub(crate) mod attention;
pub(crate) mod choice;
pub(crate) mod environment;
pub(crate) mod events;
pub(crate) mod inbound;
pub(crate) mod intent_in;
pub(crate) mod intent_out;

pub(crate) mod plan;
pub(crate) mod scratch;
pub(crate) mod script;
pub(crate) mod usage;
