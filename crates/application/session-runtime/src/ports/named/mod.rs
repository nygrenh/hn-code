//! A model somebody chose by name, and why it may no longer be there.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::{ModelChoice, re_exports::BoundedText};

use super::ResolvedModel;

/// What a profile that was chosen earlier leads to now.
#[derive(Clone, Debug)]
pub enum NamedModel {
    /// The same model, ready to use.
    Usable(ResolvedModel),
    /// It cannot be used.
    Unusable(ModelUnusable),
}

/// Why a model that was chosen earlier cannot be used.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ModelUnusable {
    /// Its profile was removed.
    ProfileRemoved,
    /// The API key of its profile is missing.
    SecretMissing,
    /// Its profile names another model now.
    OtherModel {
        /// That model.
        model: BoundedText<128>,
    },
    /// The settings of its profile do not work.
    InvalidProfile,
}

impl NamedModel {
    /// Compares what the profile of `asked` leads to with `asked`; `None` is a removed profile.
    pub fn of(asked: &ModelChoice, found: Option<ResolvedModel>) -> Self {
        match found {
            Some(model) if model.choice == *asked => Self::Usable(model),
            Some(model) => Self::Unusable(ModelUnusable::OtherModel {
                model: model.choice.model,
            }),
            None => Self::Unusable(ModelUnusable::ProfileRemoved),
        }
    }
}
