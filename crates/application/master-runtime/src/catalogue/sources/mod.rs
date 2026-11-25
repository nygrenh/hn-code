//! The catalogue sources the binary registers, at most one per provider kind.
use crate::prelude::*;

use std::{fmt, sync::Arc};

use agent::ModelCatalogSource;
use catalog::ProviderKind;

/// Model catalogue sources by provider kind. A kind without a source has no catalogue.
#[derive(Clone, Default)]
pub struct ModelCatalogs {
    sources: Vec<(ProviderKind, Arc<dyn ModelCatalogSource>)>,
}

impl ModelCatalogs {
    /// No sources.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `source` as the catalogue of `kind`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Invalid`] on `catalogs` when `kind` already has a source; nothing
    /// is changed.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub fn register(
        &mut self,
        kind: ProviderKind,
        source: Arc<dyn ModelCatalogSource>,
    ) -> Result<(), Error> {
        if self.sources.iter().any(|(known, _)| *known == kind) {
            return Err(master_runtime_err!(
                Invalid { field: "catalogs" },
                "provider kind already has a catalogue source"
            ));
        }
        self.sources.push((kind, source));
        Ok(())
    }

    /// The kinds with a source, in registration order.
    pub fn kinds(&self) -> impl Iterator<Item = ProviderKind> + '_ {
        self.sources.iter().map(|(kind, _)| *kind)
    }

    pub(crate) fn sources(&self) -> &[(ProviderKind, Arc<dyn ModelCatalogSource>)] {
        &self.sources
    }
}

impl fmt::Debug for ModelCatalogs {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModelCatalogs")
            .field("kinds", &self.kinds().collect::<Vec<_>>())
            .finish()
    }
}
