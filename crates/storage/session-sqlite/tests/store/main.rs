//! `SqliteSessionDb` against real SQLite files, through the public port.
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::expect_used,
    clippy::unwrap_in_result,
    reason = "test fixtures assert their setup invariants by panicking"
)]

// Declared first so its macros are in textual scope for every module.
#[macro_use]
mod schema_macros;

mod approvals;
mod blobs;
mod calls;
mod children;
mod choices;
mod completion;
mod context_start;
mod context_walk;
mod fence;
mod idempotency;
mod log;
mod migration_snapshot;
mod model_calls;
mod open;
mod plans;
mod props;
mod queue;
mod rebuild;
mod roots;
mod schema_context;
mod schema_log;
mod schema_projections;
mod schema_queue;
mod summaries;
mod support;
