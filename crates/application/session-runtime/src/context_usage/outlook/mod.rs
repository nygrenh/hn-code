//! What each answer to the question which model writes a summary would send, and where.
use crate::prelude::*;

use std::sync::Arc;

use id_base::ServerAddress;
use session::{ChoiceEvidence, ChoiceResolution, ModelChoice, ReadFrom, SummaryChoiceRecord};
use tokio::time::timeout;
use turn_engine::{SummaryForecast, SummaryOrder, SummaryPlan};

use crate::{ModelUnusable, NamedModel, ResolvedModel};

use super::{Branch, ContextMeter};

/// A question as clients show it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryChoiceView {
    /// The question and how it ended.
    pub record: SummaryChoiceRecord,
    /// Whether it still waits.
    pub state: ChoiceState<WriterOutlooks>,
}

/// Where a question stands; `W` tells what each answer means while it waits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChoiceState<W> {
    /// It waits for an answer.
    Open(W),
    /// It ended.
    Closed(ChoiceResolution),
}

/// The queued work a question holds back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChoiceWork {
    /// A message, or other work that a model answers.
    Message,
    /// A summary the user asked for.
    Summary,
}

/// What each answer means now. Nothing of this is stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WriterOutlooks {
    /// What goes on after the answer.
    pub work: ChoiceWork,
    /// The model that read the conversation last.
    pub old: WriterOutlook,
    /// The model it does not fit.
    pub new: WriterOutlook,
}

/// Whether a model can write the summary, and what that takes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WriterOutlook {
    /// It can.
    Ready {
        /// The server the conversation goes to.
        server: ServerAddress,
        /// What is sent and may come back.
        forecast: SummaryForecast,
    },
    /// The conversation is too long for it, even in parts.
    TooLong {
        /// Its server.
        server: ServerAddress,
    },
    /// It cannot be used.
    Unusable(ModelUnusable),
}

/// One question, copied from the actor, with what reads the conversation for it.
#[derive(Debug)]
pub(crate) struct OpenQuestion {
    pub(crate) record: SummaryChoiceRecord,
    pub(crate) work: ChoiceWork,
    /// What the summary is for.
    pub(crate) order: SummaryOrder,
    pub(crate) meter: Arc<ContextMeter>,
}

impl OpenQuestion {
    /// Estimates both answers of an open question.
    pub(crate) async fn view(self) -> Result<SummaryChoiceView, Error> {
        let state = match self.record.resolution {
            Some(resolution) => ChoiceState::Closed(resolution),
            None => ChoiceState::Open(self.outlooks().await?),
        };
        Ok(SummaryChoiceView {
            record: self.record,
            state,
        })
    }

    async fn outlooks(&self) -> Result<WriterOutlooks, Error> {
        let question = &self.record.question;
        let new = self.named(&question.new).await?;
        // What stays word for word is sized for the new model, whoever writes.
        let refused = self.record.size.evidence == ChoiceEvidence::Refused;
        let for_new = match &new {
            NamedModel::Usable(model) => {
                let limit = model.budget.input_limit();
                self.order.clone().read_by(limit, refused)
            }
            NamedModel::Unusable(_) => self.order.clone(),
        };
        let by_new = self.order.clone().after_refusal(refused);
        let old = self.named(&question.old).await?;
        Ok(WriterOutlooks {
            work: self.work,
            old: self.outlook(old, for_new).await?,
            new: self.outlook(new, by_new).await?,
        })
    }

    async fn named(&self, model: &ModelChoice) -> Result<NamedModel, Error> {
        let parts = &self.meter.parts;
        timeout(parts.deadline, parts.models.resolve_named(model))
            .await
            .map_err(|_elapsed| Error::timeout())?
    }

    async fn outlook(
        &self,
        named: NamedModel,
        order: SummaryOrder,
    ) -> Result<WriterOutlook, Error> {
        let model: ResolvedModel = match named {
            NamedModel::Usable(model) => model,
            NamedModel::Unusable(reason) => return Ok(WriterOutlook::Unusable(reason)),
        };
        let question = &self.record.question;
        let branch = Branch {
            leaf: Some(question.leaf),
            from: ReadFrom::Root(question.base_root),
        };
        let plan = Box::pin(self.meter.plan_summary(branch, &model, order)).await?;
        let server = model.server;
        let forecast = match plan {
            SummaryPlan::Ready(draft) => draft.forecast(),
            SummaryPlan::NothingNew | SummaryPlan::TooShort => {
                return Err(session_runtime_err!(
                    Internal,
                    "an open question has nothing to summarise"
                ));
            }
        };
        Ok(match forecast {
            Some(forecast) => WriterOutlook::Ready { server, forecast },
            None => WriterOutlook::TooLong { server },
        })
    }
}
