//! Actor tests against a real SQLite session, a fake provider and fake master ports.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

mod adoption;
mod approval;
mod archive;
mod branches;
mod edits;
mod feed;
mod fixtures;
mod live;
mod queue;
mod recovery;
mod retry;
mod steer;
mod stop;
mod subscription;
mod title;
mod tools;
mod turn;
mod workspace;
