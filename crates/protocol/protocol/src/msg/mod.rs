//! Message bodies by catalogue family. Workspace reads (0x0Axx) are reserved
//! until gate G6 opens and have no bodies yet.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module only declares families"
)]
use crate::prelude::*;

pub(crate) mod approval;
pub(crate) mod blob;
pub(crate) mod catalog;
pub(crate) mod choice;
pub(crate) mod connection;
pub(crate) mod delta;
pub(crate) mod environment;
pub(crate) mod error;
pub(crate) mod models;
pub(crate) mod pairing;
pub(crate) mod plan;
pub(crate) mod profile;
pub(crate) mod push;
pub(crate) mod queue;
pub(crate) mod scratch;
pub(crate) mod script;
pub(crate) mod subscribe;
pub(crate) mod usage;
pub(crate) mod work;
