//! Unit tests of the CLI internals; the end-to-end JSON contract is in `tests/cli`.
#![expect(
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]
#![expect(
    unused_imports,
    reason = "convention prelude import; the test modules use their own imports"
)]
use crate::prelude::*;

mod approval;
mod args;
mod calls;
mod choices;
mod exit;
mod history;
mod invite;
mod live;
mod local;
mod plain;
mod plans;
mod profiles;
mod queue;
mod scratch;
mod script;
mod secrets;
mod store;
mod summaries;
mod terminal;
mod tools;
mod transcript;
mod turns;
