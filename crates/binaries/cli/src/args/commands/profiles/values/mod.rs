//! Value enums of the profile and model flags, and the price parser.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use clap::ValueEnum;
use client_state::view::{
    CostView, ProviderKind, Quantization, ReasoningLevel, SortBy, SortPartition,
};

/// A provider kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum ProviderArg {
    #[value(name = "openai")]
    OpenAi,
    #[value(name = "openrouter")]
    OpenRouter,
    /// Local OpenAI-compatible server (profile setup only).
    #[value(name = "local")]
    Local,
}

impl From<ProviderArg> for ProviderKind {
    fn from(provider: ProviderArg) -> Self {
        match provider {
            ProviderArg::OpenAi => Self::OpenAi,
            ProviderArg::OpenRouter => Self::OpenRouter,
            ProviderArg::Local => Self::OpenAi,
        }
    }
}

/// A reasoning setting.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum ReasoningArg {
    Default,
    Off,
    Minimal,
    Low,
    Medium,
    High,
    #[value(name = "xhigh")]
    XHigh,
    Max,
}

impl ReasoningArg {
    /// The effort, for a level.
    pub(crate) const fn level(self) -> Option<ReasoningLevel> {
        match self {
            Self::Default | Self::Off => None,
            Self::Minimal => Some(ReasoningLevel::Minimal),
            Self::Low => Some(ReasoningLevel::Low),
            Self::Medium => Some(ReasoningLevel::Medium),
            Self::High => Some(ReasoningLevel::High),
            Self::XHigh => Some(ReasoningLevel::XHigh),
            Self::Max => Some(ReasoningLevel::Max),
        }
    }
}

/// An OpenRouter quantization.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum QuantizationArg {
    #[value(name = "int4")]
    Int4,
    #[value(name = "int8")]
    Int8,
    #[value(name = "fp4")]
    Fp4,
    #[value(name = "fp6")]
    Fp6,
    #[value(name = "fp8")]
    Fp8,
    #[value(name = "fp16")]
    Fp16,
    #[value(name = "bf16")]
    Bf16,
    #[value(name = "fp32")]
    Fp32,
    /// Providers that do not report a quantization.
    #[value(name = "unknown")]
    NotReported,
}

impl From<QuantizationArg> for Quantization {
    fn from(quantization: QuantizationArg) -> Self {
        match quantization {
            QuantizationArg::Int4 => Self::Int4,
            QuantizationArg::Int8 => Self::Int8,
            QuantizationArg::Fp4 => Self::Fp4,
            QuantizationArg::Fp6 => Self::Fp6,
            QuantizationArg::Fp8 => Self::Fp8,
            QuantizationArg::Fp16 => Self::Fp16,
            QuantizationArg::Bf16 => Self::Bf16,
            QuantizationArg::Fp32 => Self::Fp32,
            QuantizationArg::NotReported => Self::NotReported,
        }
    }
}

/// An OpenRouter provider sort key.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum SortArg {
    Price,
    Throughput,
    Latency,
}

impl From<SortArg> for SortBy {
    fn from(sort: SortArg) -> Self {
        match sort {
            SortArg::Price => Self::Price,
            SortArg::Throughput => Self::Throughput,
            SortArg::Latency => Self::Latency,
        }
    }
}

/// An OpenRouter sort partition.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum PartitionArg {
    Model,
    None,
}

impl From<PartitionArg> for SortPartition {
    fn from(partition: PartitionArg) -> Self {
        match partition {
            PartitionArg::Model => Self::Model,
            PartitionArg::None => Self::None,
        }
    }
}

/// Picodollars per USD per million tokens: 10¹² / 10⁶.
const PICO_PER_TOKEN_PER_USD_MTOK: u64 = 1_000_000;
/// Fraction digits a USD/Mtok price keeps exactly in pico-USD per token.
const PRICE_FRACTION_DIGITS: usize = 6;

/// Parses USD per million tokens, such as `0.15`, into pico-USD per token.
pub(crate) fn usd_per_mtok(text: &str) -> Result<CostView, String> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(fraction) || text.ends_with('.') {
        return Err(String::from(
            "expected a decimal USD amount per million tokens, such as 0.15",
        ));
    }
    let significant = fraction.trim_end_matches('0');
    if significant.len() > PRICE_FRACTION_DIGITS {
        return Err(String::from("at most 6 decimal places"));
    }
    let too_large = || String::from("the amount is too large");
    let whole: u64 = whole.parse().map_err(|_error| too_large())?;
    let fraction: u64 = format!("{significant:0<PRICE_FRACTION_DIGITS$}")
        .parse()
        .map_err(|_error| too_large())?;
    whole
        .checked_mul(PICO_PER_TOKEN_PER_USD_MTOK)
        .and_then(|pico| pico.checked_add(fraction))
        .map(CostView::from_pico)
        .ok_or_else(too_large)
}
