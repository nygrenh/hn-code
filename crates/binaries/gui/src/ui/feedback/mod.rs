//! Shared notices, remote results and bounded long text.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

pub(crate) use block::Block;
pub(crate) use notice::{notice, toast};
pub(crate) use remote::EmptyState;

mod block;
mod notice;
mod remote;
