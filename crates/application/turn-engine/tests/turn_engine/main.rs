//! Turn engine behaviour against a fake provider, tool registry and actor port.
#![expect(
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod blobs;
mod children;
mod context;
mod continuation;
mod contracts;
mod cut;
mod deadlines;
mod environments;
mod errors;
mod fixtures;
mod long_turn;
mod notes;
mod plans;
mod prefix;
mod replay;
mod room;
mod roots;
mod rounds;
mod script_files;
mod steer;
mod stop;
mod stubs;
mod summary;
mod tools;
mod usage;
