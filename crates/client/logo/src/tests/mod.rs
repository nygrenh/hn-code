#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::{Director, Memory, Stage, Timeline};

mod catalog;
mod director;
mod frames;
mod stream;
mod support;
mod timelines;

/// Cross-thread contracts.
const _: () = {
    const fn shared<T: Send + Sync + std::fmt::Debug>() {}
    shared::<Director>();
    shared::<Memory>();
    shared::<Stage>();
    shared::<Timeline>();
};
