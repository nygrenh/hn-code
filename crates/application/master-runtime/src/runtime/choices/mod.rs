//! The question which model writes a summary: reading it with prices, and answering it.
use crate::prelude::*;

use catalog::{ProviderKind, re_exports::PicoUsd};
use id_base::{SessionId, SummaryChoiceId};
use observe_base::tracing::debug;
use session::{ModelChoice, SummaryChoiceRecord};
use session_runtime::{
    ChoiceState, ChoiceWork, RespondSummaryChoiceRequest, SummaryChoiceResponded, WriterOutlook,
    re_exports::SummaryForecast,
};
use tokio::time::timeout;

use super::MasterRuntime;

/// A question as clients show it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryChoiceReadout {
    /// The question.
    pub record: SummaryChoiceRecord,
    /// What each answer means now, or how it ended.
    pub state: ChoiceState<WriterReadouts>,
}

/// Both answers of an open question.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WriterReadouts {
    /// What goes on after the answer.
    pub work: ChoiceWork,
    /// The model that read the conversation last.
    pub old: WriterReadout,
    /// The model it does not fit.
    pub new: WriterReadout,
}

/// What one answer means.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WriterReadout {
    /// Whether the model can write it, and what that takes.
    pub outlook: WriterOutlook,
    /// What the provider charges for it.
    pub cost: SummaryCost,
}

/// What the provider charges for a summary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SummaryCost {
    /// Nothing: the model runs on the own machine or network.
    NoCharge,
    /// At most this by the listed prices.
    UpTo(PicoUsd),
    /// No price is known.
    Unknown,
}

impl MasterRuntime {
    /// Reads a question, and while it is open what each answer would send where and cost.
    ///
    /// # Errors
    ///
    /// `Catalog` for an unknown session, `SessionUnavailable`, `Busy`, `Timeout`, and the
    /// actor's `Session` kinds, with `NotFound{SummaryChoice}` for an unknown question. A
    /// price that cannot be read is left out.
    ///
    /// # Cancellation
    ///
    /// Reads only, so dropping the future changes nothing.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn read_summary_choice(
        &self,
        session_id: SessionId,
        choice: SummaryChoiceId,
    ) -> Result<SummaryChoiceReadout, Error> {
        self.available(session_id).await?;
        let actor = self.supervisor.activate(session_id).await?;
        let view = actor.handle.summary_choice(choice).await;
        let view = view.map_err(|source| Error::session(source, "question not read"))?;
        let question = &view.record.question;
        let state = match view.state {
            ChoiceState::Open(writers) => ChoiceState::Open(WriterReadouts {
                work: writers.work,
                old: self.priced(&question.old, writers.old).await,
                new: self.priced(&question.new, writers.new).await,
            }),
            ChoiceState::Closed(resolution) => ChoiceState::Closed(resolution),
        };
        Ok(SummaryChoiceReadout {
            record: view.record,
            state,
        })
    }

    /// Answers a question; the first answer wins, and the work that waited goes on.
    ///
    /// # Errors
    ///
    /// `Catalog` for an unknown session, `SessionUnavailable`, `Busy`, and the actor's
    /// `Session` kinds: `NotFound{SummaryChoice}`, `SummaryChoiceClosed` with how it ended
    /// before (nothing changes), `IdempotencyConflict`, `Archived`, `Busy`.
    ///
    /// # Cancellation
    ///
    /// Once routed, the answer is durable even if the caller stops waiting.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn respond_summary_choice(
        &self,
        session_id: SessionId,
        request: RespondSummaryChoiceRequest,
    ) -> Result<SummaryChoiceResponded, Error> {
        self.available(session_id).await?;
        let actor = self.supervisor.activate(session_id).await?;
        let responded = actor.handle.respond_summary_choice(request).await;
        responded.map_err(|source| Error::session(source, "question not answered"))
    }

    async fn priced(&self, model: &ModelChoice, outlook: WriterOutlook) -> WriterReadout {
        let cost = match &outlook {
            WriterOutlook::Ready { server, .. } if server.is_private() => SummaryCost::NoCharge,
            WriterOutlook::Ready { forecast, .. } => self
                .max_cost(model, forecast)
                .await
                .map_or(SummaryCost::Unknown, SummaryCost::UpTo),
            WriterOutlook::TooLong { .. } | WriterOutlook::Unusable(_) => SummaryCost::Unknown,
        };
        WriterReadout { outlook, cost }
    }

    /// What `forecast` costs at the listed prices, without any cached input.
    async fn max_cost(&self, model: &ModelChoice, forecast: &SummaryForecast) -> Option<PicoUsd> {
        let kind = model.provider_kind.as_str();
        let kind = ProviderKind::ALL.iter().find(|it| it.as_str() == kind)?;
        let pricing = self.catalogs.pricing(*kind, model.model.as_str());
        let pricing = match timeout(self.shared.deadline(), pricing).await {
            Ok(Ok(pricing)) => pricing?,
            Ok(Err(error)) => {
                debug!(error = %error, "price not read");
                return None;
            }
            Err(_elapsed) => return None,
        };
        let input = pricing
            .prompt
            .amount()?
            .checked_mul(forecast.input_tokens)?;
        let output = pricing.completion.amount()?;
        input.checked_add(output.checked_mul(forecast.output_tokens)?)
    }
}
