//! Wording around the question which model writes a summary.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::re_exports::{ItemId, ProfileId, SummaryChoiceId, TurnId};
use client_state::view::{
    Actor, ChoiceEnd, ChoiceEvidence, ChoiceModelView, ChoiceQuestion, SummaryWriter,
    WithdrawnReason,
};

use crate::choice_closed;

mod card;

pub(super) fn question() -> ChoiceQuestion {
    let model = |byte, model: &str| ChoiceModelView {
        profile: ProfileId::from_bytes([byte; 16]),
        provider_kind: String::from("openrouter"),
        model: model.to_owned(),
    };
    ChoiceQuestion {
        id: SummaryChoiceId::from_bytes([1; 16]),
        item: ItemId::from_bytes([2; 16]),
        leaf: TurnId::from_bytes([3; 16]),
        old: model(1, "large"),
        new: model(2, "small"),
        conversation_tokens: 210_000,
        limit_tokens: 28_000,
        evidence: ChoiceEvidence::Estimated,
    }
}

#[test]
fn a_late_answer_names_the_model_and_the_device() {
    let end = |writer| ChoiceEnd::Answered {
        writer,
        by: Actor::Master,
    };
    let question = question();
    let cases = [
        (
            SummaryWriter::Old,
            Some(&question),
            Some("Laptop"),
            "Already answered on Laptop: large writes the summary",
        ),
        (
            SummaryWriter::New,
            Some(&question),
            None,
            "Already answered: small writes the summary",
        ),
        (
            SummaryWriter::New,
            None,
            None,
            "Already answered: the new model writes the summary",
        ),
    ];
    for (writer, question, device, expected) in cases {
        let wording = choice_closed(end(writer), question, device);
        assert_eq!(wording.headline, expected);
    }
}

#[test]
fn every_end_without_an_answer_says_that_nothing_changed() {
    for reason in [
        WithdrawnReason::MessageGone,
        WithdrawnReason::ModelChanged,
        WithdrawnReason::ConversationChanged,
        WithdrawnReason::FitsNow,
        WithdrawnReason::Unknown(9),
    ] {
        let wording = choice_closed(ChoiceEnd::Withdrawn(reason), None, None);
        assert_eq!(
            wording.detail.as_deref(),
            Some("Your answer changed nothing.")
        );
    }
}
