//! Space for the next request: when a summary is written before it, and what ends the turn when
//! that does not help.
use crate::prelude::*;

use std::{fmt, time::Duration};

use agent::ModelProvider;
use session::{
    ModelChoice, SummaryFailure,
    re_exports::{FailureClass, SummaryChoiceId, SummaryId},
};
use tokio::time::Instant;

use crate::{
    ContextBudget, ContextWindow, RequestModel, RequestSetup, SummaryDraft, SummaryError,
    SummaryOrder, SummaryPlan, SummaryStart, TurnDelta, TurnFact, TurnFailure, TurnPhase,
    UsageLevel,
    context::{ContextLoader, Fit, LoadedContext, fit},
    summary::plan_loaded,
};

use super::{Halt, Run};

const MESSAGE_TOO_LARGE: &str = "This message alone is larger than the model can read. Save it as \
     a file in the project and mention the file.";
const TOO_SMALL: &str = "This model's space is too small for this work.";
const NAME_THE_WINDOW: &str = " Its context window is not known. Set its size in the profile.";
const NOT_SUMMARISED: &str = "The conversation is full and could not be summarised.";

/// The summary an answer asked for, because the conversation does not fit the turn's model.
#[derive(Clone)]
pub struct OpeningSummary<'a> {
    /// The answer.
    pub choice: SummaryChoiceId,
    /// Another model that writes it; `None` is the turn's own.
    pub writer: Option<OtherWriter<'a>>,
    /// Whether the turn's model refused the conversation for its size before.
    pub refused: bool,
}

impl fmt::Debug for OpeningSummary<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let writer = self.writer.as_ref().map(|writer| &writer.model);
        formatter
            .debug_struct("OpeningSummary")
            .field("choice", &self.choice)
            .field("writer", &writer)
            .field("refused", &self.refused)
            .finish()
    }
}

/// A model that writes a summary for the turn's own. It never sees the turn's message.
#[derive(Clone)]
pub struct OtherWriter<'a> {
    /// The model.
    pub provider: &'a dyn ModelProvider,
    /// Its name.
    pub model: ModelChoice,
    /// Its system prompt.
    pub system: Option<String>,
    /// Its budget.
    pub budget: ContextBudget,
    /// Its server's limit from a sent request to its first event.
    pub first_event_max: Duration,
}

/// Who writes, and by which answer.
struct Writing<'w> {
    provider: &'w dyn ModelProvider,
    first_event_max: Duration,
    /// `None` is the turn's own model.
    model: Option<ModelChoice>,
    choice: Option<SummaryChoiceId>,
}

/// An answer that names the turn's own model.
pub(super) struct Asked {
    choice: SummaryChoiceId,
    refused: bool,
}

/// What was tried before the current round.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Tried {
    Nothing,
    Written,
    Failed,
}

impl Run<'_> {
    /// Has another model write the summary the user chose it for. The turn holds no slot of its
    /// own model meanwhile. Returns an answer that names the turn's own model.
    pub(super) async fn write_opening(&mut self) -> Result<Option<Asked>, Halt> {
        let Some(OpeningSummary {
            choice,
            writer,
            refused,
        }) = self.ports.opening.take()
        else {
            return Ok(None);
        };
        let Some(writer) = writer else {
            return Ok(Some(Asked { choice, refused }));
        };
        let setup = RequestSetup::new(
            writer.system,
            self.ports.tools,
            writer.provider.capabilities(),
            writer.budget,
        );
        let model = RequestModel {
            profile_id: Some(writer.model.profile_id),
            model: writer.model.model.clone(),
        };
        let mut loader = ContextLoader::default();
        let loaded = self
            .guard(loader.load(self.ports.port, &setup, Some(&model)))
            .await?;
        let order = SummaryOrder::room().read_by(self.spec.budget.input_limit(), refused);
        // With nothing to summarise, the first round finds out whether the message fits.
        if let SummaryPlan::Ready(draft) = self.plan(loaded, setup, order)? {
            let writing = Writing {
                provider: writer.provider,
                first_event_max: writer.first_event_max,
                model: Some(writer.model),
                choice: Some(choice),
            };
            if !self.summarise(&draft, writing).await? {
                return Err(Halt::fail(FailureClass::SummaryFailed, NOT_SUMMARISED));
            }
        }
        Ok(None)
    }

    /// Reads what `round` sends and writes a summary first when one is due.
    pub(super) async fn make_room(
        &mut self,
        round: u32,
        mut asked: Option<Asked>,
    ) -> Result<(RequestSetup, LoadedContext), Halt> {
        let mut tried = Tried::Nothing;
        loop {
            let (setup, loaded) = self.load_context(round).await?;
            let measured = fit(&loaded.input(&setup));
            let fit = measured.map_err(|error| Halt::from_error(error, &self.cancel))?;
            let fits = fit.usage.fits();
            let asked = asked.take();
            let go = match tried {
                Tried::Nothing => asked.is_none() && !fit.usage.summary_due(),
                Tried::Written | Tried::Failed => fits,
            };
            if go {
                return Ok((setup, loaded));
            }
            // With nothing left to summarise, one more request tells whether it is still refused.
            let try_again = fit.only_refused && self.refusal.is_none();
            match tried {
                Tried::Failed => {
                    return Err(Halt::fail(FailureClass::SummaryFailed, NOT_SUMMARISED));
                }
                Tried::Written => return Err(self.no_room(&fit)),
                Tried::Nothing if asked.is_none() && fit.usage.level == UsageLevel::Full => {
                    return match try_again {
                        true => Ok((setup, loaded)),
                        false => Err(self.no_room(&fit)),
                    };
                }
                Tried::Nothing => {}
            }
            let refused = asked.as_ref().is_some_and(|asked| asked.refused);
            let order = SummaryOrder::room().after_refusal(refused);
            let SummaryPlan::Ready(draft) = self.plan(loaded, setup.clone(), order)? else {
                if !fits && !try_again {
                    return Err(self.no_room(&fit));
                }
                return self.load_context(round).await;
            };
            let writing = Writing {
                provider: self.ports.provider,
                first_event_max: self.spec.first_event_max,
                model: None,
                choice: asked.map(|asked| asked.choice),
            };
            tried = match self.summarise(&draft, writing).await? {
                true => Tried::Written,
                false if self.refusal.is_some() => {
                    return Err(Halt::fail(FailureClass::SummaryFailed, NOT_SUMMARISED));
                }
                false => Tried::Failed,
            };
        }
    }

    fn plan(
        &self,
        loaded: LoadedContext,
        setup: RequestSetup,
        order: SummaryOrder,
    ) -> Result<SummaryPlan, Halt> {
        plan_loaded(loaded, setup, order).map_err(|error| Halt::from_error(error, &self.cancel))
    }

    /// Runs one summary from its start to its stored end; whether it was written. The time does
    /// not count against the turn.
    async fn summarise(
        &mut self,
        draft: &SummaryDraft,
        writing: Writing<'_>,
    ) -> Result<bool, Halt> {
        let summary = SummaryId::random().map_err(|source| {
            let error = turn_engine_err!(Entropy, "no summary id", source);
            Halt::from_error(error, &self.cancel)
        })?;
        let other = writing.model.is_some();
        self.commit(TurnFact::SummaryStarted(SummaryStart {
            summary,
            refused: self.refusal.is_some(),
            writer: writing.model,
            choice: writing.choice,
            prompt_version: SummaryDraft::PROMPT_VERSION,
            tokens_before: draft.tokens_before(),
        }))
        .await?;
        let joined = Instant::now();
        let ready = match other {
            true => self.until_stop(self.ports.port.wait_for_writer()).await,
            false => Ok(()),
        };
        let started = Instant::now();
        let result = match ready {
            Ok(()) => {
                self.ports.port.delta(TurnDelta::SummaryPhase {
                    summary,
                    phase: TurnPhase::WaitingForModel,
                });
                let config = &self.spec.config;
                let limit = writing.first_event_max;
                Box::pin(draft.write(writing.provider, config, limit, &self.cancel)).await
            }
            Err(halt) => Err(SummaryError::unpaid(halt)),
        };
        if other {
            self.ports.port.leave_writer();
        }
        let latency = started.elapsed();
        self.pause(joined);
        let written = result.is_ok();
        let stopped = matches!(&result, Err(error) if error.failure == SummaryFailure::Stopped);
        let ended = TurnFact::SummaryEnded {
            result: Box::new(result),
            latency,
        };
        if stopped {
            self.commit_closing(ended).await;
            return Err(Halt::Stop);
        }
        self.commit(ended).await?;
        self.summarised |= written;
        Ok(written)
    }

    /// Ends the turn so that Retry can ask who summarises.
    pub(super) fn does_not_fit(&self, refusal: TurnFailure) -> Halt {
        let model = &self.spec.model;
        let message =
            format!("This conversation does not fit {model}. Retry to choose who summarises it.");
        too_large(&message, Some(refusal))
    }

    /// Why no request can be sent, although nothing more can be summarised.
    fn no_room(&mut self, fit: &Fit) -> Halt {
        let mut message = String::from(match fit.message_too_large {
            true => MESSAGE_TOO_LARGE,
            false => TOO_SMALL,
        });
        if !fit.message_too_large && matches!(fit.usage.window, ContextWindow::Unknown { .. }) {
            message.push_str(NAME_THE_WINDOW);
        }
        too_large(&message, self.refusal.take())
    }
}

/// `message` with what the provider said, when it refused.
fn too_large(message: &str, refusal: Option<TurnFailure>) -> Halt {
    let failure = TurnFailure::new(FailureClass::ContextTooLarge, message);
    let (detail, source) = refusal.map_or((None, None), |it| (it.detail, it.source));
    Halt::Fail(Box::new(TurnFailure {
        detail,
        source,
        ..failure
    }))
}
