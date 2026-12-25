//! Runtime tests against real SQLite and file adapters, a fake provider and bounded
//! deadlines. In-crate because create crash points use a test-only fault hook.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

mod approvals;
mod attention;
mod catalogue;
mod choices;
mod create;
mod defaults;
mod delete;
mod devices;
mod environments;
mod fixtures;
mod folder;
mod janitor;
mod lifecycle;
mod open_files;
mod pairing;
mod physical;
mod plans;
mod profiles;
mod projects;
mod queue;
mod readouts;
mod resources;
mod scratch;
mod sessions;
mod slots;
mod startup;
