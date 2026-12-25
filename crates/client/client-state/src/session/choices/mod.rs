//! Projects the questions which model writes a summary into the view.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::sync::Arc;

use event_log::EncodedRecord;
use event_records::{ChoiceOutcome, SummaryChoiceAsked, SummaryChoiceResolved};

use super::SessionModel;
use crate::view::{
    ChoiceEnd, ChoiceEvidence, ChoiceQuestion, ChoiceView, EndedChoice, IntegrityFailure,
    SessionChange, SummaryWriter, WithdrawnReason,
};
use crate::wire::{choice::recorded_model, events::actor_view};

impl SessionModel {
    pub(super) fn choice_asked(
        &mut self,
        record: &EncodedRecord,
        body: SummaryChoiceAsked,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let seq = header.seq().get();
        self.require_turn(body.leaf_turn_id, seq)?;
        let choices = &mut self.view.choices;
        if choices.open().is_some() || choices.get(body.choice_id).is_some() {
            return Err(Self::invalid(seq));
        }
        choices.all.push(Arc::new(ChoiceView {
            question: ChoiceQuestion {
                id: body.choice_id,
                item: body.item_id,
                leaf: body.leaf_turn_id,
                old: recorded_model(body.old),
                new: recorded_model(body.new),
                conversation_tokens: body.conversation_tokens,
                limit_tokens: body.limit_tokens,
                evidence: ChoiceEvidence::from_code(body.evidence.code()),
            },
            asked_at: header.occurred_at(),
            ended: None,
        }));
        changes.push(SessionChange::SummaryChoice(body.choice_id));
        Ok(())
    }

    pub(super) fn choice_resolved(
        &mut self,
        record: &EncodedRecord,
        body: &SummaryChoiceResolved,
        changes: &mut Vec<SessionChange>,
    ) -> Result<(), IntegrityFailure> {
        let header = record.record();
        let answered = |writer| ChoiceEnd::Answered {
            writer,
            by: actor_view(header.actor()),
        };
        let end = match body.outcome {
            ChoiceOutcome::Old => answered(SummaryWriter::Old),
            ChoiceOutcome::New => answered(SummaryWriter::New),
            ChoiceOutcome::Withdrawn(reason) => {
                ChoiceEnd::Withdrawn(WithdrawnReason::from_code(reason.code()))
            }
        };
        let last = self.view.choices.all.last_mut();
        let open = last
            .filter(|choice| choice.question.id == body.choice_id && choice.ended.is_none())
            .ok_or_else(|| Self::invalid(header.seq().get()))?;
        Arc::make_mut(open).ended = Some(EndedChoice {
            end,
            at: header.occurred_at(),
        });
        changes.push(SessionChange::SummaryChoice(body.choice_id));
        Ok(())
    }
}
