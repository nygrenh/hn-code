//! What a turn needs before it is claimed: its model, and after a switch to one that cannot hold
//! the conversation, who summarises it.
use crate::prelude::*;

use std::{convert::Infallible, num::NonZeroUsize, sync::Arc, time::Duration};

use runtime_base::TaskOwner;
use session::{
    ChoiceNeed, ChoiceSize, ReadFrom,
    re_exports::{ProfileId, SummaryChoiceId},
};
use tokio::{sync::oneshot, time::timeout};
use turn_engine::{SummaryOrder, SummaryPlan};
use work_queue::WorkItem;

use crate::{
    ContextMeter, ModelResolver, ResolvedModel, WorkOrigin,
    actor::{
        SessionActor,
        choice::{QuestionPlace, WriterDecision, WriterQuestion},
    },
    context_usage::Branch,
};

use super::{Admission, Admitted};

/// Whether a turn can be claimed.
pub(in crate::actor) enum TurnStart {
    /// It can. Without a usable profile the claim fails it.
    Ready(Option<Box<ReadyTurn>>),
    /// A person has to choose first who summarises.
    Ask(Box<ChoiceNeed>),
    /// It cannot, and why.
    Refused(String),
}

/// What a turn runs with.
pub(in crate::actor) struct ReadyTurn {
    pub(in crate::actor) model: ResolvedModel,
    /// Whether another model read the conversation last.
    pub(in crate::actor) switched: bool,
    /// The summary to write first.
    pub(in crate::actor) opening: Option<Opening>,
}

/// The summary an answer asked for.
pub(in crate::actor) struct Opening {
    pub(in crate::actor) choice: SummaryChoiceId,
    /// The old model, when the answer named that one.
    pub(in crate::actor) writer: Option<Box<ResolvedModel>>,
    /// Whether the turn's model refused the conversation before.
    pub(in crate::actor) refused: bool,
}

/// What an admission needs, copied from the actor.
struct Preparation {
    models: Arc<dyn ModelResolver>,
    meter: Arc<ContextMeter>,
    profile: Option<ProfileId>,
    writer: WriterQuestion,
    deadline: Duration,
}

impl Preparation {
    async fn start(self) -> Result<TurnStart, Error> {
        let model = timeout(self.deadline, self.models.resolve(self.profile))
            .await
            .map_err(|_elapsed| Error::timeout())??;
        let Some(model) = model else {
            return Ok(TurnStart::Ready(None));
        };
        let place = self.writer.switched_to(&model.choice);
        let ready = |model, opening| {
            TurnStart::Ready(Some(Box::new(ReadyTurn {
                model,
                switched: place.is_some(),
                opening,
            })))
        };
        let Some(place) = place else {
            return Ok(ready(model, None));
        };
        let refused = self.writer.was_refused(place, &model.choice);
        let Some(size) = self.overflow(place, &model, refused).await? else {
            return Ok(ready(model, None));
        };
        let models = self.models.as_ref();
        let decision = self
            .writer
            .decide(&model.choice, size, models, self.deadline)
            .await?;
        let opening = |choice, writer| {
            Some(Opening {
                choice,
                writer,
                refused,
            })
        };
        Ok(match decision {
            WriterDecision::New(None) => ready(model, None),
            WriterDecision::New(Some(choice)) => ready(model, opening(choice, None)),
            WriterDecision::Old(old, choice) => ready(model, opening(choice, Some(old))),
            WriterDecision::Ask(need) => TurnStart::Ask(Box::new(need)),
            WriterDecision::NobodyToAsk(old) => TurnStart::Refused(format!(
                "This conversation does not fit {}. Switch back to {} to go on.",
                model.choice.model, old.model
            )),
        })
    }

    /// By how much the conversation alone is too long for `model`; `None` when it fits, or when
    /// there is nothing a summary could cover.
    async fn overflow(
        &self,
        place: QuestionPlace,
        model: &ResolvedModel,
        refused: bool,
    ) -> Result<Option<ChoiceSize>, Error> {
        let branch = Branch {
            leaf: Some(place.leaf),
            from: ReadFrom::Root(place.root),
        };
        let order = SummaryOrder::room().after_refusal(refused);
        let plan = Box::pin(self.meter.plan_summary(branch, model, order)).await?;
        Ok(match plan {
            SummaryPlan::Ready(draft) => draft.overflow(),
            SummaryPlan::NothingNew | SummaryPlan::TooShort => None,
        })
    }
}

impl SessionActor {
    /// Waits for `session-active` and prepares the turn off the loop. The item heads the turn
    /// lane, so the conversation stays as it is meanwhile.
    pub(super) fn admit(&mut self, item: &WorkItem) -> Result<(), Error> {
        let active = self.active.clone();
        // A placement that fails is reported by the claim.
        let placed = self.session.placement(item, &mut self.ids).ok();
        let place = placed.and_then(|placed| {
            let root = placed.start.root;
            let stored = |root| self.session.state().tree().root(root).is_some();
            // A fresh start reads only its plan.
            root.is_none_or(stored).then_some(QuestionPlace {
                leaf: placed.parent?,
                root,
            })
        });
        let state = self.session.state();
        let preparation = Preparation {
            models: Arc::clone(&self.ports.models),
            meter: self.usage.meter(),
            profile: item
                .overrides()
                .profile
                .or_else(|| state.policy().default_profile()),
            writer: self.writer_question(item, place),
            deadline: self.config.parts().store_op_deadline,
        };
        let (sender, result) = oneshot::channel();
        let mut owner = TaskOwner::with_parent("session-admission", NonZeroUsize::MIN, &self.token);
        owner
            .spawn("admission", move |_cancel| async move {
                let admitted = async {
                    let share = active.share(WorkOrigin::Person).await?;
                    Ok((share, Box::pin(preparation.start()).await?))
                }
                .await;
                // A dropped receiver means the actor gave up; the permit is released here.
                let _gone = sender.send(Admitted::Turn(admitted));
                Ok::<(), Infallible>(())
            })
            .map_err(|source| {
                session_runtime_err!(Internal, "admission task not started", source)
            })?;
        self.admission = Some(Admission {
            item: item.id(),
            _owner: owner,
            result,
        });
        Ok(())
    }
}
