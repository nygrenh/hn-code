//! Provider kind picker entries, from what the master offers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

use client_state::view::ProviderKind;

use crate::projects::Offers;

/// A provider kind picker entry with the master's label.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct KindChoice(pub(crate) ProviderKind, pub(crate) String);

impl fmt::Display for KindChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.1)
    }
}

/// The kinds a profile can be added with: those the master offers and this build knows.
pub(crate) fn choices(offers: Option<&Offers>) -> Vec<KindChoice> {
    offers
        .map(|o| o.provider_kinds.as_slice())
        .unwrap_or_default()
        .iter()
        .filter(|(kind, _)| !matches!(kind, ProviderKind::Unknown(_)))
        .map(|(kind, label)| KindChoice(*kind, label.clone()))
        .collect()
}

/// The master's label for `kind`, else its registry name.
pub(crate) fn label(offers: Option<&Offers>, kind: ProviderKind) -> String {
    offers
        .and_then(|o| o.provider_kinds.iter().find(|(k, _)| *k == kind))
        .map_or_else(
            || client_present::provider_kind(kind).headline.into_owned(),
            |(_, label)| label.clone(),
        )
}
