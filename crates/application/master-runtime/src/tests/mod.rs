//! Runtime tests against real SQLite and file adapters, a fake provider and bounded
//! deadlines. In-crate because create crash points use a test-only fault hook.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

mod attention;
mod create;
mod delete;
mod devices;
mod fixtures;
mod lifecycle;
mod pairing;
mod profiles;
mod projects;
mod queue;
mod resources;
mod sessions;
mod startup;
