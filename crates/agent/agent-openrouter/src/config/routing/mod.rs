//! Provider routing: the chat request's `provider` object.
use crate::prelude::*;

use money_base::PicoUsd;
use std::collections::HashSet;

/// Most provider slugs each of `order`, `only` and `ignore` may list.
pub const MAX_ROUTING_PROVIDERS: usize = 16;

const MAX_SLUG_BYTES: usize = 64;

/// Defines a closed enum with its OpenRouter wire names.
macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident { $( $(#[$vmeta:meta])* $variant:ident => $text:literal, )+ }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )+
        }

        impl $name {
            /// Every value.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// Returns OpenRouter's name for the value.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $( Self::$variant => $text, )+
                }
            }
        }
    };
}

wire_enum!(
    /// A model weight quantization OpenRouter can filter on.
    Quantization {
        /// 4-bit integer.
        Int4 => "int4",
        /// 8-bit integer.
        Int8 => "int8",
        /// 4-bit float.
        Fp4 => "fp4",
        /// 6-bit float.
        Fp6 => "fp6",
        /// 8-bit float.
        Fp8 => "fp8",
        /// 16-bit float.
        Fp16 => "fp16",
        /// bfloat16.
        Bf16 => "bf16",
        /// 32-bit float.
        Fp32 => "fp32",
        /// Not reported by the provider.
        Unknown => "unknown",
    }
);

wire_enum!(
    /// What OpenRouter sorts providers by.
    SortBy {
        /// Lowest price first.
        Price => "price",
        /// Highest throughput first.
        Throughput => "throughput",
        /// Lowest latency first.
        Latency => "latency",
    }
);

wire_enum!(
    /// Whether sorting is partitioned by model when fallbacks are configured.
    SortPartition {
        /// Sort providers within each model.
        Model => "model",
        /// Sort across all models.
        None => "none",
    }
);

/// Whether OpenRouter may fall back to providers outside the preference list.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FallbackPolicy {
    /// Omit the field; OpenRouter's default applies.
    #[default]
    Default,
    /// Allow fallbacks.
    Allow,
    /// Use only the listed providers.
    Deny,
}

/// Whether a provider must support every request parameter.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ParameterPolicy {
    /// Omit the field; OpenRouter's default applies.
    #[default]
    Default,
    /// Route only to providers supporting all parameters.
    Require,
}

/// Whether providers that store or train on data may be used.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DataCollection {
    /// Omit the field; OpenRouter's default applies.
    #[default]
    Default,
    /// Allow such providers.
    Allow,
    /// Exclude such providers.
    Deny,
}

/// Whether only zero-data-retention endpoints may be used.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum RetentionPolicy {
    /// Omit the field; OpenRouter's default applies.
    #[default]
    Default,
    /// Route only to zero-data-retention endpoints.
    ZeroRetentionOnly,
}

/// Provider sort order. A passive record.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RoutingSort {
    /// Sort key.
    pub by: SortBy,
    /// Partitioning across fallback models.
    pub partition: SortPartition,
}

/// A hard per-token price limit; at least one side is set.
///
/// Sent as USD per million tokens, the unit of OpenRouter's `max_price`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MaxPrice {
    prompt: Option<PicoUsd>,
    completion: Option<PicoUsd>,
}

impl MaxPrice {
    /// Creates a limit per prompt and completion token.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] when both sides are `None`. No side effects.
    pub fn try_new(prompt: Option<PicoUsd>, completion: Option<PicoUsd>) -> Result<Self, Error> {
        if prompt.is_none() && completion.is_none() {
            return Err(agent_openrouter_err!(
                InvalidConfig,
                "max price sets neither prompt nor completion"
            ));
        }
        Ok(Self { prompt, completion })
    }

    /// Returns the limit per prompt token.
    pub const fn prompt(self) -> Option<PicoUsd> {
        self.prompt
    }

    /// Returns the limit per completion token.
    pub const fn completion(self) -> Option<PicoUsd> {
        self.completion
    }
}

/// The fields of a [`ProviderRouting`], validated together by [`ProviderRouting::try_new`].
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct ProviderRoutingParts {
    /// Provider slugs to try first, in order.
    pub order: Vec<String>,
    /// Provider slugs allowed exclusively; empty allows all.
    pub only: Vec<String>,
    /// Provider slugs never used.
    pub ignore: Vec<String>,
    /// Fallback beyond the preference list.
    pub allow_fallbacks: FallbackPolicy,
    /// Parameter support requirement.
    pub require_parameters: ParameterPolicy,
    /// Data-collection policy.
    pub data_collection: DataCollection,
    /// Zero-data-retention requirement.
    pub zdr: RetentionPolicy,
    /// Accepted quantizations; empty accepts all.
    pub quantizations: Vec<Quantization>,
    /// Provider sort order.
    pub sort: Option<RoutingSort>,
    /// Hard price limit.
    pub max_price: Option<MaxPrice>,
    /// Preferred minimum p50 throughput, in tokens per second.
    pub preferred_min_throughput: Option<u32>,
    /// Preferred maximum p50 latency, in milliseconds.
    pub preferred_max_latency_ms: Option<u32>,
}

/// Validated provider routing. The default omits the `provider` object.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct ProviderRouting {
    parts: ProviderRoutingParts,
}

impl ProviderRouting {
    /// Validates routing settings.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidConfig`] when a slug list exceeds
    /// [`MAX_ROUTING_PROVIDERS`] or repeats a slug, a slug is empty, longer than
    /// 64 bytes or has a byte outside `a-z 0-9 . _ / -`, `only` and `ignore`
    /// share a slug, a quantization repeats, or a throughput or latency
    /// preference is zero. No side effects.
    pub fn try_new(parts: ProviderRoutingParts) -> Result<Self, Error> {
        check_slugs(&parts.order, "provider order")?;
        check_slugs(&parts.only, "provider only list")?;
        check_slugs(&parts.ignore, "provider ignore list")?;
        if parts.ignore.iter().any(|slug| parts.only.contains(slug)) {
            return Err(agent_openrouter_err!(
                InvalidConfig,
                "a provider is both allowed exclusively and ignored"
            ));
        }
        let mut seen = HashSet::new();
        if !parts.quantizations.iter().all(|value| seen.insert(*value)) {
            return Err(agent_openrouter_err!(
                InvalidConfig,
                "quantization list repeats a value"
            ));
        }
        if parts.preferred_min_throughput == Some(0) || parts.preferred_max_latency_ms == Some(0) {
            return Err(agent_openrouter_err!(
                InvalidConfig,
                "routing preference must be nonzero"
            ));
        }
        Ok(Self { parts })
    }

    /// Returns the validated fields.
    pub const fn parts(&self) -> &ProviderRoutingParts {
        &self.parts
    }

    /// Returns whether every field is left to OpenRouter's defaults.
    pub fn is_default(&self) -> bool {
        self.parts == ProviderRoutingParts::default()
    }
}

fn check_slugs(slugs: &[String], label: &str) -> Result<(), Error> {
    if slugs.len() > MAX_ROUTING_PROVIDERS {
        return Err(agent_openrouter_err!(
            InvalidConfig,
            format!("{label} lists too many providers")
        ));
    }
    let mut seen = HashSet::with_capacity(slugs.len());
    for slug in slugs {
        if !is_slug(slug) {
            return Err(agent_openrouter_err!(
                InvalidConfig,
                format!("{label} has an invalid provider slug")
            ));
        }
        if !seen.insert(slug.as_str()) {
            return Err(agent_openrouter_err!(
                InvalidConfig,
                format!("{label} repeats a provider")
            ));
        }
    }
    Ok(())
}

fn is_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= MAX_SLUG_BYTES
        && slug.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'.' | b'_' | b'/' | b'-')
        })
}
