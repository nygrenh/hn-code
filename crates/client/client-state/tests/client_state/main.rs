//! Public-API tests of the client core, driven by a scripted master.
#![expect(
    clippy::panic,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test fixtures assert their setup invariants by panicking"
)]

mod ahead;
mod approvals;
mod attention;
mod branches;
mod caller_key;
mod catalog;
mod chain;
mod choices;
mod common;
mod conflict;
mod context_usage;
mod contracts;
mod convergence;
mod correlation;
mod defaults;
mod devices;
mod drafts;
mod environments;
mod fixtures;
mod handshake;
mod invite;
mod lifecycle;
mod local_server;
mod merged;
mod outbox;
mod permissions;
mod plans;
mod projects;
mod properties;
mod providers;
mod queue;
mod requests;
mod resync;
mod scratch;
mod secrets;
mod store;
mod suggested_rule;
mod summaries;
mod tool_args;
mod tool_events;
mod tools;
mod transcript;
mod unknown_kinds;
mod upload;
mod work_item;
mod workspace;
