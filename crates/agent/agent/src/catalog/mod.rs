use crate::prelude::*;

use base::BoxFuture;
use money_base::Price;
use runtime_base::CancellationToken;
use std::collections::HashSet;
use time_base::Timestamp;

pub use date::CatalogDate;
pub use flags::{
    Modality, ModalitySet, ModelParam, ReasoningEffortName, ReasoningEfforts, SupportedParams,
};
pub use names::{
    CatalogModelId, CatalogModelName, MAX_CATALOG_MODEL_ID_BYTES, MAX_CATALOG_MODEL_NAME_BYTES,
};

mod date;
mod flags;
mod names;

/// Most models one [`ModelCatalog`] may hold.
pub const MAX_CATALOG_MODELS: usize = 5000;

/// A model's prices. A passive record; every field's invariants live in [`Price`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ModelPricing {
    /// Per input token.
    pub prompt: Price,
    /// Per output token.
    pub completion: Price,
    /// Per input token read from the provider's cache, when listed.
    pub input_cache_read: Option<Price>,
    /// Per input token written to the provider's cache, when listed.
    pub input_cache_write: Option<Price>,
    /// Per internal reasoning token, when listed.
    pub internal_reasoning: Option<Price>,
    /// Per request, when listed.
    pub request: Option<Price>,
}

/// How a catalogue model supports reasoning. A passive record.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ReasoningSupport {
    /// Whether reasoning cannot be turned off.
    pub mandatory: bool,
    /// Accepted effort levels; empty when the provider lists none.
    pub efforts: ReasoningEfforts,
    /// Whether a reasoning token budget is accepted.
    pub supports_budget: bool,
}

/// One entry of a provider's model catalogue.
///
/// A passive record: each field's invariants live in its type. Descriptions
/// are not kept.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelDescriptor {
    /// Routable model id.
    pub id: CatalogModelId,
    /// Display name.
    pub name: CatalogModelName,
    /// Context window in tokens, when listed.
    pub context_length: Option<u32>,
    /// Largest completion in tokens, when listed.
    pub max_completion_tokens: Option<u32>,
    /// Prices.
    pub pricing: ModelPricing,
    /// Request parameters hn-code knows that the model accepts.
    pub supported: SupportedParams,
    /// Reasoning support, when listed.
    pub reasoning: Option<ReasoningSupport>,
    /// Input modalities hn-code knows.
    pub input_modalities: ModalitySet,
    /// Date after which the model is withdrawn, when listed.
    pub expires_on: Option<CatalogDate>,
    /// When the provider added the model.
    pub created: Timestamp,
}

/// A validated model catalogue in the provider's order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelCatalog {
    models: Vec<ModelDescriptor>,
    skipped: u32,
}

impl ModelCatalog {
    /// Validates a catalogue; `skipped` counts provider entries left out as malformed.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidResponse`] when there are more than
    /// [`MAX_CATALOG_MODELS`] models or two share an id. No side effects.
    pub fn try_new(models: Vec<ModelDescriptor>, skipped: u32) -> Result<Self, Error> {
        if models.len() > MAX_CATALOG_MODELS {
            return Err(agent_err!(
                InvalidResponse,
                "catalogue exceeds the model bound"
            ));
        }
        let mut ids = HashSet::with_capacity(models.len());
        if !models.iter().all(|model| ids.insert(&model.id)) {
            return Err(agent_err!(
                InvalidResponse,
                "catalogue lists a model id twice"
            ));
        }
        Ok(Self { models, skipped })
    }

    /// Returns the models in the provider's order.
    pub fn models(&self) -> &[ModelDescriptor] {
        &self.models
    }

    /// Returns the models in the provider's order.
    pub fn into_models(self) -> Vec<ModelDescriptor> {
        self.models
    }

    /// Returns how many provider entries were left out as malformed.
    pub const fn skipped(&self) -> u32 {
        self.skipped
    }
}

/// Model catalogue port. An open, object-safe trait: sources are adapters.
pub trait ModelCatalogSource: Send + Sync {
    /// Fetches the whole catalogue once.
    ///
    /// # Deadlines
    ///
    /// None are enforced here; the caller bounds the future and drops it on
    /// expiry.
    ///
    /// # Cancellation
    ///
    /// Dropping the future aborts the fetch; no work is detached. When
    /// `cancel` fires, the future resolves to [`ErrorKind::Cancelled`]. The
    /// fetch is read-only and commits no state, so no cleanup is owed.
    ///
    /// # Errors
    ///
    /// Returns a semantic [`ErrorKind`] with its source chain:
    /// `InvalidResponse` for a malformed or oversized catalogue (single
    /// malformed entries are skipped instead), `Transport`, `Timeout`,
    /// `RateLimited` or `Unavailable` for provider failures, `Cancelled`.
    /// Implementations do not retry.
    ///
    /// # Panics
    ///
    /// Implementations must not panic on provider input or I/O failure.
    fn fetch(&self, cancel: CancellationToken) -> BoxFuture<'_, Result<ModelCatalog, Error>>;
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn ModelCatalogSource>();
    assert_send_sync::<ModelCatalog>();
    assert_send_sync::<ModelDescriptor>();
};
