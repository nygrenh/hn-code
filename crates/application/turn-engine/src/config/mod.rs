//! Deadlines and bounds of one turn (S3-1 §2.8). `approval_timeout` is session policy.
use crate::prelude::*;

use std::time::Duration;

const MIN_BLOCK_BYTES: usize = 4;
const MINUTE: u64 = 60;

/// The unvalidated values of a [`TurnConfig`]; [`Default`] holds the S3-1 defaults.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TurnConfigParts {
    /// Request sent to first stream event.
    pub provider_first_event: Duration,
    /// Gap between stream events.
    pub provider_idle: Duration,
    /// One provider round.
    pub provider_call_max: Duration,
    /// Upper bound on any tool's declared deadline.
    pub tool_deadline_max: Duration,
    /// Time a tool gets past its deadline before its future is dropped.
    pub tool_kill_grace: Duration,
    /// Turn time excluding approval waits.
    pub turn_active_budget: Duration,
    /// Rounds per turn.
    pub max_tool_rounds: u32,
    /// Wait for the folder, process or model; enforced behind the port.
    pub resource_wait_max: Duration,
    /// From a Stop to the engine's return.
    pub stop_drain_deadline: Duration,
    /// One store transaction; enforced by the actor.
    pub store_op_deadline: Duration,
    /// Largest block; a longer one ends and a new one starts.
    pub max_block_bytes: usize,
    /// Most tool calls one round may request.
    pub max_tool_calls_per_round: usize,
}

impl Default for TurnConfigParts {
    fn default() -> Self {
        Self {
            provider_first_event: Duration::from_secs(60),
            provider_idle: Duration::from_secs(120),
            provider_call_max: Duration::from_secs(15 * MINUTE),
            tool_deadline_max: Duration::from_secs(30 * MINUTE),
            tool_kill_grace: Duration::from_secs(3),
            turn_active_budget: Duration::from_secs(60 * MINUTE),
            max_tool_rounds: session::DEFAULT_MAX_TOOL_ROUNDS,
            resource_wait_max: Duration::from_secs(10 * MINUTE),
            stop_drain_deadline: Duration::from_secs(10),
            store_op_deadline: Duration::from_secs(10),
            max_block_bytes: 8 * 1024 * 1024,
            max_tool_calls_per_round: 64,
        }
    }
}

/// Validated deadlines and bounds. A cheap value, copied per turn.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TurnConfig(TurnConfigParts);

impl TurnConfig {
    /// Validates the parts.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] naming the field for a zero deadline or
    /// count, or a `max_block_bytes` that cannot hold one character. No side effects.
    pub fn try_new(parts: TurnConfigParts) -> Result<Self, Error> {
        let deadlines = [
            ("provider_first_event", parts.provider_first_event),
            ("provider_idle", parts.provider_idle),
            ("provider_call_max", parts.provider_call_max),
            ("tool_deadline_max", parts.tool_deadline_max),
            ("turn_active_budget", parts.turn_active_budget),
            ("resource_wait_max", parts.resource_wait_max),
            ("stop_drain_deadline", parts.stop_drain_deadline),
            ("store_op_deadline", parts.store_op_deadline),
        ];
        if let Some((field, _)) = deadlines.iter().find(|(_, value)| value.is_zero()) {
            return Err(invalid(field));
        }
        if parts.max_tool_rounds == 0 {
            return Err(invalid("max_tool_rounds"));
        }
        if parts.max_block_bytes < MIN_BLOCK_BYTES {
            return Err(invalid("max_block_bytes"));
        }
        if parts.max_tool_calls_per_round == 0 {
            return Err(invalid("max_tool_calls_per_round"));
        }
        Ok(Self(parts))
    }

    /// Returns the validated values.
    pub const fn parts(&self) -> &TurnConfigParts {
        &self.0
    }
}

fn invalid(field: &'static str) -> Error {
    turn_engine_err!(InvalidConfig { field }, "turn config value is invalid")
}
