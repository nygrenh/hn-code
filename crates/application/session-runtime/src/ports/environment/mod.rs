//! The port that gives calls their project's command environment.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use base::BoxFuture;
use exec::CommandEnvironment;
use turn_engine::EnvironmentAnswer;

/// Decides what the commands of the project's next call run with.
///
/// An open, object-safe port owned by master-runtime, which bounds it. The answer's
/// [`CommandEnvironment::is_active`] tells later whether the project still uses it.
pub trait CommandEnvironments: Send + Sync {
    /// Returns the active environment, or why it must not be used now. An operational
    /// failure is a refusal too: a call never falls back to another environment.
    ///
    /// Dropping the future changes nothing.
    fn acquire(&self) -> BoxFuture<'_, EnvironmentAnswer>;
}

/// Always the baseline, for projects without captured environments.
#[derive(Clone, Copy, Debug, Default)]
pub struct BaselineEnvironment;

impl CommandEnvironments for BaselineEnvironment {
    fn acquire(&self) -> BoxFuture<'_, EnvironmentAnswer> {
        Box::pin(async { EnvironmentAnswer::Ready(CommandEnvironment::default()) })
    }
}
