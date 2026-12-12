//! Editable values, their acknowledged baseline and typed field validation.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::fmt;

/// The values in a form and the last values acknowledged by the master.
/// A form with a secret uses a baseline type that contains only ordinary fields.
pub(crate) struct Draft<T, B = T> {
    values: T,
    baseline: B,
}

impl<T, B> Draft<T, B> {
    pub(crate) const fn new(values: T, baseline: B) -> Self {
        Self { values, baseline }
    }

    pub(crate) const fn values(&self) -> &T {
        &self.values
    }

    pub(crate) const fn values_mut(&mut self) -> &mut T {
        &mut self.values
    }

    pub(crate) const fn baseline(&self) -> &B {
        &self.baseline
    }

    /// Records the latest acknowledged values. Editable values may still hold
    /// changes for subsequent phases.
    pub(crate) fn acknowledge(&mut self, baseline: B) {
        self.baseline = baseline;
    }

    /// Compares the ordinary input fields with the acknowledged baseline.
    /// A caller with a secret also checks whether that field still has a value.
    pub(crate) fn is_dirty_by(&self, project: impl FnOnce(&T) -> B) -> bool
    where
        B: PartialEq,
    {
        project(&self.values) != self.baseline
    }
}

impl<T, B> fmt::Debug for Draft<T, B> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Draft").finish_non_exhaustive()
    }
}

/// One issue a form can associate with an editable field.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FieldIssue<F, I> {
    pub(crate) field: F,
    pub(crate) issue: I,
}

/// Pure field validation. The owner maps issues to wording and applies remote
/// availability and submission constraints separately.
pub(crate) trait Validate {
    type Field;
    type Issue;

    fn validate(&self) -> Vec<FieldIssue<Self::Field, Self::Issue>>;
}
