//! Picker entries of the routing section.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

use client_state::view::{SortBy, SortPartition};

/// A three-way policy: OpenRouter's default, allow or deny.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Tri {
    #[default]
    Default,
    Allow,
    Deny,
}

impl Tri {
    pub(crate) const ALL: [Self; 3] = [Self::Default, Self::Allow, Self::Deny];
}

impl fmt::Display for Tri {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Default => "default",
            Self::Allow => "allow",
            Self::Deny => "deny",
        })
    }
}

/// A provider sort picker entry; `None` is OpenRouter's default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct SortChoice(pub(crate) Option<SortBy>);

impl fmt::Display for SortChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            None => formatter.write_str("default order"),
            Some(by) => write!(
                formatter,
                "by {}",
                client_present::sort_by(by).headline(client_present::Case::Lower)
            ),
        }
    }
}

/// A sort partition picker entry; `None` is OpenRouter's default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct PartitionChoice(pub(crate) Option<SortPartition>);

impl PartitionChoice {
    pub(crate) const ALL: [Self; 3] = [
        Self(None),
        Self(Some(SortPartition::Model)),
        Self(Some(SortPartition::None)),
    ];
}

impl fmt::Display for PartitionChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            None => formatter.write_str("default partition"),
            Some(partition) => write!(
                formatter,
                "partition: {}",
                client_present::sort_partition(partition).headline(client_present::Case::Lower)
            ),
        }
    }
}
