//! Shared draft, validation and submission contracts for mounted forms.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

pub(crate) use draft::{Draft, FieldIssue, Validate};
pub(crate) use failure::{PhaseFailure, Recovery};
pub(crate) use submission::{Binding, Failure, PhaseState, Purpose, Submission};
pub(crate) use view::{modal, progress};

mod draft;
mod failure;
mod submission;
mod view;

#[cfg(test)]
mod tests;
