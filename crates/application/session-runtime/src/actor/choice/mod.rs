//! Which model writes a summary: the new one, or the one the user chose. Nothing is sent
//! before this is decided, and an open question holds no resource.
use crate::prelude::*;

use std::time::Duration;

use session::{
    ChoiceEnd, ChoiceNeed, ChoiceQuestion, ChoiceResolution, ChoiceSize, ConflictCurrent,
    IdempotencyOutcome, IdempotencyRecord, ModelChoice, SummaryChoices, SummaryWriter, TurnTree,
    choice_digest,
    re_exports::{Attribution, ContextRootId, ItemId, SummaryChoiceId, TurnId},
};
use tokio::time::timeout;
use turn_engine::SummaryOrder;
use work_queue::{ItemPayload, Lane, TurnPayload, WorkItem};

use crate::{
    ChoiceWork, ModelResolver, NamedModel, ResolvedModel, RespondSummaryChoiceRequest,
    RuntimeEntity, SummaryChoiceResponded, context_usage::OpenQuestion,
};

use super::{SessionActor, now, turn::Admission, work::Seen};

/// What a question about the head of the turn lane depends on, copied for its admission.
pub(super) struct WriterQuestion {
    item: ItemId,
    /// Whether a person started this and can be asked.
    person: bool,
    /// The question without the new model; `None` before any model read this line.
    old: Option<OldReader>,
    choices: SummaryChoices,
    tree: TurnTree,
}

/// The conversation a question is about.
#[derive(Clone, Copy, Debug)]
pub(super) struct QuestionPlace {
    /// Its last turn.
    pub(super) leaf: TurnId,
    /// The root it is read from.
    pub(super) root: Option<ContextRootId>,
}

struct OldReader {
    place: QuestionPlace,
    model: ModelChoice,
}

/// Who writes the summary of a conversation that one request of the new model cannot hold.
pub(super) enum WriterDecision {
    /// The new model, by this answer or because no other model read the conversation.
    New(Option<SummaryChoiceId>),
    /// The model that read it last, by this answer.
    Old(Box<ResolvedModel>, SummaryChoiceId),
    /// A person has to choose first.
    Ask(ChoiceNeed),
    /// The same, but no person started this. Names the model that read it last.
    NobodyToAsk(ModelChoice),
}

impl WriterQuestion {
    /// The conversation, when another model than `new` read it last.
    pub(super) fn switched_to(&self, new: &ModelChoice) -> Option<QuestionPlace> {
        self.switched(new).map(|old| old.place)
    }

    /// Whether `new` refused the conversation for its size before.
    pub(super) fn was_refused(&self, place: QuestionPlace, new: &ModelChoice) -> bool {
        self.tree.was_refused(place.leaf, place.root, new)
    }

    fn switched(&self, new: &ModelChoice) -> Option<&OldReader> {
        self.old
            .as_ref()
            .filter(|old| old.model.profile_id != new.profile_id || old.model.model != new.model)
    }

    /// Decides for the switch to `new`, which the conversation exceeds by `size`.
    ///
    /// An answer for a model that cannot be used any more counts as none.
    pub(super) async fn decide(
        &self,
        new: &ModelChoice,
        size: ChoiceSize,
        models: &dyn ModelResolver,
        deadline: Duration,
    ) -> Result<WriterDecision, Error> {
        let Some(old) = self.switched(new) else {
            return Ok(WriterDecision::New(None));
        };
        let question = ChoiceQuestion {
            leaf: old.place.leaf,
            base_root: old.place.root,
            old: old.model.clone(),
            new: new.clone(),
        };
        match self.choices.answer(&question, &self.tree) {
            Some((choice, SummaryWriter::New)) => return Ok(WriterDecision::New(Some(choice))),
            Some((choice, SummaryWriter::Old)) => {
                let named = timeout(deadline, models.resolve_named(&old.model))
                    .await
                    .map_err(|_elapsed| Error::timeout())??;
                if let NamedModel::Usable(model) = named {
                    return Ok(WriterDecision::Old(Box::new(model), choice));
                }
            }
            None => {}
        }
        Ok(if self.person {
            WriterDecision::Ask(ChoiceNeed {
                item: self.item,
                question,
                size,
            })
        } else {
            WriterDecision::NobodyToAsk(question.old)
        })
    }
}

impl SessionActor {
    /// Copies what decides who writes a summary of the conversation at `place` for `item`, the
    /// head of the turn lane.
    pub(super) fn writer_question(
        &self,
        item: &WorkItem,
        place: Option<QuestionPlace>,
    ) -> WriterQuestion {
        let state = self.session.state();
        let old = place.and_then(|place| {
            let model = state.tree().last_reader(place.leaf)?;
            Some(OldReader { place, model })
        });
        WriterQuestion {
            item: item.id(),
            person: item.submitted().by.is_person(),
            old,
            choices: state.choices().clone(),
            tree: state.tree().clone(),
        }
    }

    /// Records that `need` waits for an answer; one that is open already stays as it is.
    pub(super) async fn ask_writer(&mut self, need: ChoiceNeed) -> Result<(), Error> {
        self.asked_for = Some(need.item);
        let open = self.session.state().choices().pending();
        if open.is_some_and(|open| open.question == need.question) {
            return Ok(());
        }
        let planned = self
            .session
            .ask_choice(need, now()?, &mut self.ids)
            .map_err(|source| Error::session(source, "question planning failed"))?;
        self.commit(planned).await.map(drop)
    }

    /// Whether `item` waits for an answer and nothing changed since it was asked.
    pub(super) fn awaits_writer(&self, item: ItemId) -> bool {
        self.asked_for == Some(item) && self.session.state().choices().pending().is_some()
    }

    /// Has the head of the turn lane admitted afresh, because what decides about it changed.
    pub(super) fn readmit_turn_lane(&mut self) {
        self.asked_for = None;
        let queue = self.session.queue();
        let in_lane = |admission: &Admission| {
            let item = queue.item(admission.item);
            item.is_some_and(|item| item.lane() == &Lane::Turn)
        };
        if self.admission.as_ref().is_some_and(in_lane) {
            self.admission = None;
        }
    }

    /// Records an answer; the item that waited is then admitted again.
    pub(super) async fn respond_summary_choice(
        &mut self,
        request: RespondSummaryChoiceRequest,
    ) -> Result<SummaryChoiceResponded, Error> {
        self.ensure_open()?;
        let RespondSummaryChoiceRequest {
            choice,
            writer,
            by,
            key,
        } = request;
        let digest = choice_digest(choice, writer);
        let responded = |replayed| SummaryChoiceResponded {
            choice,
            writer,
            replayed,
        };
        let reference = match self.check_key(by, key, digest).await? {
            Seen::Replay(_) => return Ok(responded(true)),
            Seen::New(reference) => reference,
        };
        let at = now()?;
        let outcome = IdempotencyOutcome::new(Vec::new())
            .map_err(|source| Error::session(source, "idempotency outcome rejected"))?;
        let record = IdempotencyRecord {
            reference,
            command_kind: session::CommandKindText::ChooseSummaryWriter,
            digest,
            item_id: None,
            outcome,
            created_at: at,
        };
        let by = Attribution { by, at };
        let planned = self
            .session
            .answer_choice(choice, writer, by, Some(record), &mut self.ids)
            .map_err(|error| self.choice_refused(choice, error))?;
        self.commit(planned).await?;
        self.readmit_turn_lane();
        Ok(responded(false))
    }

    /// What a client needs to show `choice`; the asker estimates the rest.
    pub(super) fn open_question(&self, choice: SummaryChoiceId) -> Result<OpenQuestion, Error> {
        let state = self.session.state();
        let record = state.choices().get(choice).ok_or_else(no_such_choice)?;
        let item = self.session.queue().item(record.item_id);
        let (work, order) = match item.map(WorkItem::payload) {
            Some(ItemPayload::Turn(TurnPayload::Summarise { focus })) => {
                (ChoiceWork::Summary, SummaryOrder::command(focus.clone()))
            }
            _ => (ChoiceWork::Message, SummaryOrder::room()),
        };
        Ok(OpenQuestion {
            record: record.clone(),
            work,
            order,
            meter: self.usage.meter(),
        })
    }

    /// Names who was first; a refusal never stops the actor.
    fn choice_refused(&self, choice: SummaryChoiceId, error: session::Error) -> Error {
        match error.kind() {
            session::ErrorKind::NotFound { .. } => no_such_choice(),
            session::ErrorKind::Conflict {
                current: ConflictCurrent::ChoiceClosed,
                ..
            } => {
                let record = self.session.state().choices().get(choice);
                let Some(ChoiceResolution { end, by, .. }) = record.and_then(|it| it.resolution)
                else {
                    return no_such_choice();
                };
                let message = match end {
                    ChoiceEnd::Answered(_) => "the question was answered before",
                    ChoiceEnd::Withdrawn(_) => "the question no longer matters",
                };
                session_runtime_err!(SummaryChoiceClosed { end, by }, message)
            }
            _ => Error::session(error, "answer rejected"),
        }
    }
}

fn no_such_choice() -> Error {
    session_runtime_err!(
        NotFound {
            entity: RuntimeEntity::SummaryChoice
        },
        "no such question"
    )
}
