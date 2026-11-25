use crate::prelude::*;

/// Longest [`CatalogModelId`], in bytes.
pub const MAX_CATALOG_MODEL_ID_BYTES: usize = 128;

/// Longest [`CatalogModelName`], in bytes.
pub const MAX_CATALOG_MODEL_NAME_BYTES: usize = 128;

/// A routable model id from a provider catalogue, such as `vendor/model`.
#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CatalogModelId(String);

/// A model's display name from a provider catalogue.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct CatalogModelName(String);

label_newtype!(
    CatalogModelId,
    MAX_CATALOG_MODEL_ID_BYTES,
    "catalogue model id is invalid"
);
label_newtype!(
    CatalogModelName,
    MAX_CATALOG_MODEL_NAME_BYTES,
    "catalogue model name is invalid"
);
