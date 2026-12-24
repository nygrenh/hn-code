//! Every reason a summary was not written says so in its own words.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::view::{FailureClass, SummaryProblem};

use crate::{failure_class, summary_problem};

#[test]
fn every_problem_has_its_own_words_and_a_models_failure_those_of_its_class() {
    let problems = [
        SummaryProblem::UnusableAnswer,
        SummaryProblem::NotSmaller,
        SummaryProblem::TooLong,
        SummaryProblem::Stopped,
        SummaryProblem::Interrupted,
        SummaryProblem::Model(FailureClass::ProviderBilling),
    ];
    let mut said: Vec<_> = problems
        .iter()
        .map(|problem| summary_problem(*problem, None).headline)
        .collect();
    assert_eq!(
        said.last(),
        Some(&failure_class(FailureClass::ProviderBilling, None).headline)
    );
    said.sort();
    said.dedup();
    assert_eq!(said.len(), problems.len());
}
