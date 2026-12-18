//! Shared notices and remote results.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

pub(crate) use notice::{dismiss_action, notice, toast};
pub(crate) use remote::EmptyState;

mod notice;
mod remote;
