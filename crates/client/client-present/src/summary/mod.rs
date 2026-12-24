//! Why a conversation was not summarised.
use crate::prelude::*;

use client_state::re_exports::ProfileId;
use client_state::view::SummaryProblem;

use crate::ending::failure_class;

/// The cause of a summary that was not written, and a relevant action. `profile` is the
/// writer's. The master's message says more and can be shown as the detail.
pub fn summary_problem(problem: SummaryProblem, profile: Option<ProfileId>) -> Wording {
    match problem {
        SummaryProblem::Model(class) => failure_class(class, profile),
        SummaryProblem::UnusableAnswer => {
            Wording::label("The model did not write a usable summary").with_next(NextStep::Retry)
        }
        SummaryProblem::NotSmaller => Wording::label("The summary would not have freed any space"),
        SummaryProblem::TooLong => {
            Wording::label("The conversation is too long for this model to summarise")
                .with_next(NextStep::ChooseModel)
        }
        SummaryProblem::Stopped => Wording::label("The summary was stopped"),
        SummaryProblem::Interrupted => {
            Wording::label("The master stopped while the summary was being written")
                .with_next(NextStep::Retry)
        }
    }
}
