//! OpenRouter profile settings: model fallbacks and provider routing.
use crate::prelude::*;

use std::{collections::HashSet, hash::Hash};

use crate::ModelName;

pub use routing::{
    DataCollection, FallbackPolicy, LatencyMillis, MAX_ROUTING_PROVIDERS, MaxPrice,
    ParameterPolicy, ProviderRouting, ProviderRoutingParts, ProviderSlug, Quantization,
    RetentionPolicy, RoutingSort, SortBy, SortPartition, TokensPerSecond,
};

mod routing;

/// Most fallback models a profile may list.
pub const MAX_FALLBACK_MODELS: usize = 8;

/// Fallback models in priority order: at most [`MAX_FALLBACK_MODELS`], unique.
/// [`ModelProfile::from_parts`](crate::ModelProfile::from_parts) rejects the primary model.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct FallbackModels(Vec<ModelName>);

impl FallbackModels {
    /// Returns the models in priority order.
    #[must_use]
    pub fn as_slice(&self) -> &[ModelName] {
        &self.0
    }

    /// Returns whether no fallback is configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns whether `model` is a fallback.
    #[must_use]
    pub fn contains(&self, model: &ModelName) -> bool {
        self.0.contains(model)
    }
}

impl TryFrom<Vec<ModelName>> for FallbackModels {
    type Error = Error;

    fn try_from(models: Vec<ModelName>) -> Result<Self, Error> {
        check_list(&models, MAX_FALLBACK_MODELS, "fallback_models")?;
        Ok(Self(models))
    }
}

impl From<FallbackModels> for Vec<ModelName> {
    fn from(models: FallbackModels) -> Self {
        models.0
    }
}

/// OpenRouter-only profile settings. Each part validates itself; the primary-model
/// rule needs the profile and runs in `ModelProfile::from_parts`.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct OpenRouterSettings {
    fallback_models: FallbackModels,
    routing: ProviderRouting,
}

impl OpenRouterSettings {
    /// Combines validated parts.
    #[must_use]
    pub const fn new(fallback_models: FallbackModels, routing: ProviderRouting) -> Self {
        Self {
            fallback_models,
            routing,
        }
    }

    /// Returns the fallback models.
    #[must_use]
    pub const fn fallback_models(&self) -> &FallbackModels {
        &self.fallback_models
    }

    /// Returns the provider routing.
    #[must_use]
    pub const fn routing(&self) -> &ProviderRouting {
        &self.routing
    }
}

/// Checks a list's length bound and that its items are unique.
fn check_list<T: Eq + Hash>(items: &[T], max: usize, field: &'static str) -> Result<(), Error> {
    if items.len() > max {
        return Err(catalog_err!(
            Invalid { field },
            format!("{field} has more than {max} entries")
        ));
    }
    let mut seen = HashSet::with_capacity(items.len());
    if items.iter().all(|item| seen.insert(item)) {
        Ok(())
    } else {
        Err(catalog_err!(
            Invalid { field },
            format!("{field} has a duplicate entry")
        ))
    }
}
