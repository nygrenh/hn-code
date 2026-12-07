//! GUI rendering of shared response wording.
use crate::prelude::*;

use client_state::view::{FailureClass, TurnFinish};

use super::wording_text;

pub(crate) fn human_turn_failure(class: FailureClass) -> String {
    wording_text(client_present::failure_class(class, None))
}

pub(crate) fn ending_lines(finish: &TurnFinish) -> (String, Vec<String>) {
    let ending = client_present::turn_ending(finish, None);
    let mut headline = ending.outcome.headline.into_owned();
    if let Some(failure) = ending.failure {
        headline.push_str(". ");
        headline.push_str(&wording_text(failure));
    }
    let mut details: Vec<String> = ending
        .outcome
        .detail
        .into_iter()
        .map(|text| text.into_owned())
        .collect();
    details.extend(
        [ending.interruption, ending.effects, ending.cleanup]
            .into_iter()
            .flatten()
            .map(wording_text),
    );
    details.extend(
        ending
            .provider_detail
            .as_deref()
            .map(client_present::provider_quote),
    );
    (headline, details)
}
