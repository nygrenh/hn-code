use crate::prelude::*;

/// Longest [`ServedModel`], in bytes; matches `ModelCallCompleted.served_model`.
pub const MAX_SERVED_MODEL_BYTES: usize = 128;

/// Longest [`ServedProvider`], in bytes; matches `ModelCallCompleted.served_provider`.
pub const MAX_SERVED_PROVIDER_BYTES: usize = 64;

/// The model that actually served a round, as the provider names it.
///
/// It differs from the requested model when a router fell back.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct ServedModel(String);

/// The upstream provider that served a round, as a router names it.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct ServedProvider(String);

label_newtype!(
    ServedModel,
    MAX_SERVED_MODEL_BYTES,
    "served model name is invalid"
);
label_newtype!(
    ServedProvider,
    MAX_SERVED_PROVIDER_BYTES,
    "served provider name is invalid"
);
