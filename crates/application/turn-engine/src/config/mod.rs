//! Deadlines and bounds of one turn (S3-1 §2.8). `approval_timeout` is session policy.
use crate::prelude::*;

use std::time::Duration;

use crate::engine::{MAX_INTENT_BYTES, MAX_RESULT_BYTES};

const MIN_BLOCK_BYTES: usize = 4;
const MINUTE: u64 = 60;
const MEBIBYTE: usize = 1024 * 1024;
// The byte semaphores count in u32 permits.
const MAX_BUDGET_BYTES: usize = u32::MAX as usize >> 1;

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
    /// All requests of one summary together, beside the turn's own time.
    pub summary_max: Duration,
    /// Turn time excluding approval waits.
    pub turn_active_budget: Duration,
    /// Wait for the folder, process or model; enforced behind the port.
    pub resource_wait_max: Duration,
    /// From a Stop to the engine's return.
    pub stop_drain_deadline: Duration,
    /// One store transaction; enforced by the actor.
    pub store_op_deadline: Duration,
    /// Largest block; a longer one ends and a new one starts.
    pub max_block_bytes: usize,
    /// Argument bytes of one script's open calls; a call past it is refused.
    pub max_pending_intent_bytes: usize,
    /// Result bytes one script's children may hold undelivered; past it they wait to start.
    pub max_result_bytes_in_flight: usize,
}

impl Default for TurnConfigParts {
    fn default() -> Self {
        Self {
            provider_first_event: Duration::from_secs(60),
            provider_idle: Duration::from_secs(120),
            provider_call_max: Duration::from_secs(15 * MINUTE),
            summary_max: Duration::from_secs(30 * MINUTE),
            tool_deadline_max: Duration::from_secs(30 * MINUTE),
            tool_kill_grace: Duration::from_secs(3),
            turn_active_budget: Duration::from_secs(60 * MINUTE),
            resource_wait_max: Duration::from_secs(10 * MINUTE),
            stop_drain_deadline: Duration::from_secs(10),
            store_op_deadline: Duration::from_secs(10),
            max_block_bytes: 8 * MEBIBYTE,
            max_pending_intent_bytes: 32 * MEBIBYTE,
            max_result_bytes_in_flight: 64 * MEBIBYTE,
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
    /// count, a `max_block_bytes` that cannot hold one character, or a byte budget
    /// below its largest single charge. No side effects.
    pub fn try_new(parts: TurnConfigParts) -> Result<Self, Error> {
        let deadlines = [
            ("provider_first_event", parts.provider_first_event),
            ("provider_idle", parts.provider_idle),
            ("provider_call_max", parts.provider_call_max),
            ("summary_max", parts.summary_max),
            ("tool_deadline_max", parts.tool_deadline_max),
            ("turn_active_budget", parts.turn_active_budget),
            ("resource_wait_max", parts.resource_wait_max),
            ("stop_drain_deadline", parts.stop_drain_deadline),
            ("store_op_deadline", parts.store_op_deadline),
        ];
        if let Some((field, _)) = deadlines.iter().find(|(_, value)| value.is_zero()) {
            return Err(invalid(field));
        }
        if parts.max_block_bytes < MIN_BLOCK_BYTES {
            return Err(invalid("max_block_bytes"));
        }
        // Each budget must fit its largest single charge, or that call could never run.
        let budgets = [
            (
                "max_pending_intent_bytes",
                parts.max_pending_intent_bytes,
                MAX_INTENT_BYTES,
            ),
            (
                "max_result_bytes_in_flight",
                parts.max_result_bytes_in_flight,
                MAX_RESULT_BYTES,
            ),
        ];
        for (field, value, least) in budgets {
            if !(least..=MAX_BUDGET_BYTES).contains(&value) {
                return Err(invalid(field));
            }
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
