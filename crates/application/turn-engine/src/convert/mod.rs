//! Explicit conversions between agent port values and stored values.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::SubCallStatus;
use session::re_exports::{BlockKind, EffectSet, FinishReason, ToolStatus, Usage};
use work_queue::Effect as QueueEffect;

/// Converts a tool's declared effect to the work-queue vocabulary.
pub const fn effect_from_agent(effect: agent::Effect) -> QueueEffect {
    match effect {
        agent::Effect::ReadWorkspace => QueueEffect::ReadWorkspace,
        agent::Effect::WriteWorkspace => QueueEffect::WriteWorkspace,
        agent::Effect::RunProcess => QueueEffect::RunProcess,
        agent::Effect::Network => QueueEffect::Network,
        agent::Effect::External => QueueEffect::External,
        agent::Effect::Delegates => QueueEffect::Delegates,
    }
}

/// Converts a work-queue effect to the tool vocabulary.
pub const fn effect_to_agent(effect: QueueEffect) -> agent::Effect {
    match effect {
        QueueEffect::ReadWorkspace => agent::Effect::ReadWorkspace,
        QueueEffect::WriteWorkspace => agent::Effect::WriteWorkspace,
        QueueEffect::RunProcess => agent::Effect::RunProcess,
        QueueEffect::Network => agent::Effect::Network,
        QueueEffect::External => agent::Effect::External,
        QueueEffect::Delegates => agent::Effect::Delegates,
    }
}

/// Converts a declared set to its stored form; both share the stored bit layout.
pub const fn effect_set_to_record(effects: agent::EffectSet) -> EffectSet {
    EffectSet::from_bits(effects.bits())
}

/// Converts provider token counts and cost to the stored form.
pub const fn usage_to_record(usage: agent::TokenUsage) -> Usage {
    Usage {
        input: usage.input,
        output: usage.output,
        reasoning: usage.reasoning,
        cache_read: usage.cache_read,
        cache_write: usage.cache_write,
        cost: usage.cost,
        upstream_cost: usage.upstream_cost,
    }
}

pub(crate) const fn block_kind_to_record(kind: agent::BlockKind) -> BlockKind {
    match kind {
        agent::BlockKind::Text => BlockKind::Text,
        agent::BlockKind::Thinking => BlockKind::Thinking,
    }
}

/// `None` for a kind this build cannot send back to a provider.
pub(crate) const fn block_kind_from_record(kind: BlockKind) -> Option<agent::BlockKind> {
    match kind {
        BlockKind::Text => Some(agent::BlockKind::Text),
        BlockKind::Thinking => Some(agent::BlockKind::Thinking),
        BlockKind::Unknown(_) => None,
    }
}

pub(crate) const fn finish_to_record(reason: agent::FinishReason) -> FinishReason {
    match reason {
        agent::FinishReason::EndTurn => FinishReason::EndTurn,
        agent::FinishReason::ToolUse => FinishReason::ToolUse,
        agent::FinishReason::MaxTokens => FinishReason::MaxTokens,
        agent::FinishReason::ContentFilter => FinishReason::ContentFilter,
        agent::FinishReason::Other => FinishReason::Other,
    }
}

pub(crate) const fn tool_status_to_record(status: &agent::ToolStatus) -> ToolStatus {
    match status {
        agent::ToolStatus::Ok => ToolStatus::Ok,
        agent::ToolStatus::Error { .. } => ToolStatus::Error,
        agent::ToolStatus::TimedOut => ToolStatus::TimedOut,
        agent::ToolStatus::Cancelled => ToolStatus::Cancelled,
    }
}

/// How a recorded status reads to a script.
pub fn sub_call_status(status: ToolStatus) -> SubCallStatus {
    match status {
        ToolStatus::Ok => SubCallStatus::Ok,
        ToolStatus::Error => SubCallStatus::Error,
        ToolStatus::NotPermitted => SubCallStatus::NotPermitted,
        ToolStatus::Denied => SubCallStatus::Denied,
        ToolStatus::ApprovalTimedOut => SubCallStatus::ApprovalTimedOut,
        ToolStatus::TimedOut => SubCallStatus::TimedOut,
        ToolStatus::Cancelled => SubCallStatus::Cancelled,
        ToolStatus::Interrupted | ToolStatus::Unknown(_) => SubCallStatus::Interrupted,
        ToolStatus::WorkspaceBusy => SubCallStatus::WorkspaceBusy,
        ToolStatus::ResourceBusy => SubCallStatus::ResourceBusy,
        ToolStatus::EnvironmentChanged => SubCallStatus::EnvironmentChanged,
    }
}
