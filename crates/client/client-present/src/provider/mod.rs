//! Model and routing option names.
use crate::prelude::*;

use client_state::view::{
    ProviderKind, Quantization, ReasoningLevel, SortBy, SortPartition, WindowSource,
};

/// The provider that supplies a model.
pub const fn provider_kind(kind: ProviderKind) -> Wording {
    Wording::label(match kind {
        ProviderKind::OpenAi => "OpenAI",
        ProviderKind::OpenRouter => "OpenRouter",
        ProviderKind::Unknown(_) => "Unknown provider",
    })
}

/// How much work the model should spend reasoning.
pub const fn reasoning_level(level: ReasoningLevel) -> Wording {
    Wording::label(match level {
        ReasoningLevel::Minimal => "Minimal",
        ReasoningLevel::Low => "Low",
        ReasoningLevel::Medium => "Medium",
        ReasoningLevel::High => "High",
        ReasoningLevel::XHigh => "Extra high",
        ReasoningLevel::Max => "Maximum",
        ReasoningLevel::Unknown(_) => "Unknown effort",
    })
}

/// Where a profile's context window size came from.
pub const fn window_source(source: WindowSource) -> Wording {
    Wording::label(match source {
        WindowSource::User => "Set by you",
        WindowSource::Catalogue => "From the model catalogue",
        WindowSource::Server => "Reported by the server",
        WindowSource::Unknown(_) => "Unknown source",
    })
}

/// Human wording for a saved-profile local model listing outcome.
pub const fn local_model_list_status(status: client_state::view::LocalModelListStatus) -> Wording {
    use client_state::view::LocalModelListStatus as Status;
    match status {
        Status::Listed => Wording::label("Models listed"),
        Status::Unsupported => Wording::label("Model listing is unsupported"),
        Status::AuthenticationFailed => Wording::label("Authentication rejected"),
        Status::Unavailable => Wording::label("Endpoint unavailable"),
        Status::InvalidResponse => Wording::label("Endpoint returned an invalid model list"),
        Status::TimedOut => Wording::label("Model listing timed out"),
        Status::RateLimited => Wording::label("Endpoint rate limited model listing"),
        _ => Wording::label("Model listing status unknown"),
    }
}

/// The numerical precision reported by a provider.
pub const fn quantization(value: Quantization) -> Wording {
    Wording::label(match value {
        Quantization::Int4 => "INT4",
        Quantization::Int8 => "INT8",
        Quantization::Fp4 => "FP4",
        Quantization::Fp6 => "FP6",
        Quantization::Fp8 => "FP8",
        Quantization::Fp16 => "FP16",
        Quantization::Bf16 => "BF16",
        Quantization::Fp32 => "FP32",
        Quantization::NotReported => "Not reported",
        Quantization::Unknown(_) => "Unknown precision",
    })
}

/// How the provider orders available routes.
pub const fn sort_by(value: SortBy) -> Wording {
    Wording::label(match value {
        SortBy::Price => "Price",
        SortBy::Throughput => "Throughput",
        SortBy::Latency => "Latency",
        SortBy::Unknown(_) => "Unknown sort order",
    })
}

/// Whether provider routes are grouped by model.
pub const fn sort_partition(value: SortPartition) -> Wording {
    Wording::label(match value {
        SortPartition::Model => "Group by model",
        SortPartition::None => "No grouping",
        SortPartition::Unknown(_) => "Unknown grouping",
    })
}
