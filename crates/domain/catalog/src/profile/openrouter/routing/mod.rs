//! OpenRouter provider routing (the chat request's `provider` object).
use crate::prelude::*;

use money_base::PicoUsd;

use super::check_list;

/// Most provider slugs each of `order`, `only` and `ignore` may list.
pub const MAX_ROUTING_PROVIDERS: usize = 16;

text_newtype!(
    /// An OpenRouter provider slug such as `anthropic` or `deepinfra/turbo`.
    ProviderSlug,
    "provider_slug",
    1,
    64,
    check_provider_slug
);

bounded_param!(
    /// A preferred minimum throughput in tokens per second.
    TokensPerSecond,
    u32,
    "preferred_min_throughput",
    1,
    1_000_000
);

bounded_param!(
    /// A preferred maximum latency in milliseconds.
    LatencyMillis,
    u32,
    "preferred_max_latency",
    1,
    3_600_000
);

named_enum!(
    /// A model weight quantization OpenRouter can filter on.
    Quantization,
    "quantization" {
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

named_enum!(
    /// What OpenRouter sorts providers by.
    SortBy,
    "sort" {
        /// Lowest price first.
        Price => "price",
        /// Highest throughput first.
        Throughput => "throughput",
        /// Lowest latency first.
        Latency => "latency",
    }
);

named_enum!(
    /// Whether sorting is partitioned by model when fallbacks are configured.
    SortPartition,
    "sort_partition" {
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

/// Provider sort order.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RoutingSort {
    /// Sort key.
    pub by: SortBy,
    /// Partitioning across fallback models.
    pub partition: SortPartition,
}

/// A hard per-token price limit; at least one side is set.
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
    /// Returns [`ErrorKind::Invalid`] on `max_price` when both sides are `None`.
    pub fn new(prompt: Option<PicoUsd>, completion: Option<PicoUsd>) -> Result<Self, Error> {
        if prompt.is_none() && completion.is_none() {
            return Err(catalog_err!(
                Invalid { field: "max_price" },
                "max price sets neither prompt nor completion"
            ));
        }
        Ok(Self { prompt, completion })
    }

    /// Returns the limit per prompt token.
    #[must_use]
    pub const fn prompt(self) -> Option<PicoUsd> {
        self.prompt
    }

    /// Returns the limit per completion token.
    #[must_use]
    pub const fn completion(self) -> Option<PicoUsd> {
        self.completion
    }
}

/// The fields of a [`ProviderRouting`], validated together on construction.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct ProviderRoutingParts {
    /// Providers to try first, in order.
    pub order: Vec<ProviderSlug>,
    /// Providers allowed exclusively; empty allows all.
    pub only: Vec<ProviderSlug>,
    /// Providers never used.
    pub ignore: Vec<ProviderSlug>,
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
    /// Preferred minimum p50 throughput.
    pub preferred_min_throughput: Option<TokensPerSecond>,
    /// Preferred maximum p50 latency.
    pub preferred_max_latency: Option<LatencyMillis>,
}

/// Validated OpenRouter provider routing. The default omits every field.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct ProviderRouting {
    parts: ProviderRoutingParts,
}

impl ProviderRouting {
    /// Validates routing settings.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::Invalid`] on `provider_order`, `provider_only` or
    /// `provider_ignore` when a list exceeds [`MAX_ROUTING_PROVIDERS`] or repeats a
    /// slug, on `provider_ignore` when it shares a slug with `only`, and on
    /// `quantizations` when one repeats.
    pub fn new(parts: ProviderRoutingParts) -> Result<Self, Error> {
        check_list(&parts.order, MAX_ROUTING_PROVIDERS, "provider_order")?;
        check_list(&parts.only, MAX_ROUTING_PROVIDERS, "provider_only")?;
        check_list(&parts.ignore, MAX_ROUTING_PROVIDERS, "provider_ignore")?;
        check_list(
            &parts.quantizations,
            Quantization::ALL.len(),
            "quantizations",
        )?;
        if parts.ignore.iter().any(|slug| parts.only.contains(slug)) {
            return Err(catalog_err!(
                Invalid {
                    field: "provider_ignore"
                },
                "a provider is both allowed exclusively and ignored"
            ));
        }
        Ok(Self { parts })
    }

    /// Returns the validated fields.
    #[must_use]
    pub const fn parts(&self) -> &ProviderRoutingParts {
        &self.parts
    }

    /// Returns the validated fields by value.
    #[must_use]
    pub fn into_parts(self) -> ProviderRoutingParts {
        self.parts
    }
}

fn check_provider_slug(value: &str) -> Result<(), Error> {
    if value.bytes().all(|byte| {
        byte.is_ascii_lowercase()
            || byte.is_ascii_digit()
            || matches!(byte, b'.' | b'_' | b'/' | b'-')
    }) {
        Ok(())
    } else {
        Err(catalog_err!(
            Invalid {
                field: "provider_slug"
            },
            "provider slug has a character outside a-z, 0-9, ., _, / and -"
        ))
    }
}
