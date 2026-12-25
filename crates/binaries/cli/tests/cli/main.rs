//! The `hn-code` binary against an in-test master over loopback: JSON shapes,
//! exit codes and secret handling, with every wait bounded.
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod calls;
mod calls_script;
mod choices;
mod choices_script;
mod common;
mod connect;
mod defaults;
mod environments;
mod environments_script;
mod fake;
mod files;
mod files_script;
mod history;
mod idempotency;
mod json;
mod live_script;
mod master;
mod pairing;
mod pairing_script;
mod plans;
mod plans_script;
mod profiles;
mod profiles_script;
mod projects;
mod queue_script;
mod reset;
mod script;
mod secrets;
mod servers;
mod setup;
mod stream;
mod summaries;
mod summaries_script;
mod work;
