//! Actor tests against a real SQLite session, a fake provider and fake master ports.
#![expect(clippy::indexing_slicing, reason = "test assertions")]
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

mod adoption;
mod approval;
mod approval_request;
mod archive;
mod branches;
mod changes;
mod children;
mod choices;
mod collect;
mod edits;
mod environments;
mod faults;
mod feed;
mod fixtures;
mod live;
mod locks;
mod model_waits;
mod plans;
mod queue;
mod recovery;
mod replay;
mod requests;
mod requeue;
mod retry;
mod room;
mod script_files;
mod spill;
mod steer;
mod stop;
mod subscription;
mod summaries;
mod title;
mod tools;
mod turn;
mod usage;
mod waits;
mod workspace;
