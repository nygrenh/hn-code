//! How full the model's window is, measured beside the actor and never in it.
use crate::prelude::*;

use std::{fmt, path::PathBuf, sync::Arc, time::Duration};

use agent::ToolComposition;
use session::{
    SessionDb, SessionSummary,
    re_exports::{BoundedText, ContextRootId, EventSeq, ProfileId, TurnId},
};
use tokio::{sync::Mutex, time::timeout};
use turn_engine::{
    ContextUsage, RequestModel, RequestSetup, SummaryOrder, SummaryPlan, measure_next, plan_summary,
};

use crate::{ModelResolver, ResolvedModel, SessionBlobs, prompt::system_prompt};

pub(crate) use feed::UsageFeed;
pub(crate) use outlook::OpenQuestion;
pub use outlook::{ChoiceState, SummaryChoiceView, WriterOutlook, WriterOutlooks};
pub(crate) use reader::BranchReader;

mod feed;
mod outlook;
mod reader;

/// How full the window is with the next request, and what was measured.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextUsageView {
    /// The measure.
    pub usage: ContextUsage,
    /// The head when the measurement was asked for.
    pub head_seq: EventSeq,
    /// The active leaf; `None` before the first turn.
    pub leaf: Option<TurnId>,
    /// The context root the next request starts from.
    pub root: Option<ContextRootId>,
    /// The profile of the next request.
    pub profile_id: ProfileId,
    /// Its model.
    pub model: BoundedText<128>,
}

/// What to measure: a branch and the model that reads it next.
#[derive(Clone, Debug)]
pub(crate) struct UsageTarget {
    pub(crate) head_seq: EventSeq,
    pub(crate) leaf: Option<TurnId>,
    pub(crate) model: TargetModel,
}

#[derive(Clone, Debug)]
pub(crate) enum TargetModel {
    /// The running turn's, which stays when the profile changes meanwhile.
    Running(ResolvedModel),
    /// The one this profile names now.
    Profile(Option<ProfileId>),
}

/// What a [`ContextMeter`] reads through.
#[derive(Clone)]
pub struct ContextMeterParts {
    /// The session database; only read.
    pub db: Arc<dyn SessionDb>,
    /// Resolves the session's default profile.
    pub models: Arc<dyn ModelResolver>,
    /// Reads long messages and replay state.
    pub blobs: Arc<dyn SessionBlobs>,
    /// What every turn of the session is offered.
    pub tools: Arc<ToolComposition>,
    /// The project folder the system prompt names.
    pub folder: PathBuf,
    /// Bounds each read and the profile lookup.
    pub deadline: Duration,
}

/// Measures what the next request of one session would use, with the turn engine's measure.
pub struct ContextMeter {
    parts: ContextMeterParts,
    /// One measurement at a time, whoever asks.
    turn: Mutex<()>,
}

impl fmt::Debug for ContextMeter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContextMeter")
            .field("folder", &self.parts.folder)
            .field("deadline", &self.parts.deadline)
            .finish_non_exhaustive()
    }
}

impl ContextMeter {
    /// Creates a meter; nothing is read yet.
    pub fn new(parts: ContextMeterParts) -> Self {
        Self {
            parts,
            turn: Mutex::new(()),
        }
    }

    /// Measures a session nobody runs, at its active leaf and with its default profile.
    /// `None` means the session has no usable profile, so no request can be made.
    ///
    /// # Errors
    ///
    /// `Port` when the profile lookup or a read failed, `Timeout` when the lookup took longer
    /// than the deadline. No side effects.
    ///
    /// # Cancellation
    ///
    /// Reads only, so dropping the future changes nothing. Each read has its own deadline;
    /// the caller bounds the whole.
    pub async fn measure_stored(
        &self,
        summary: &SessionSummary,
    ) -> Result<Option<ContextUsageView>, Error> {
        self.measure(UsageTarget {
            head_seq: summary.head.seq(),
            leaf: summary.active_leaf,
            model: TargetModel::Profile(summary.default_profile_id),
        })
        .await
    }

    pub(crate) async fn measure(
        &self,
        target: UsageTarget,
    ) -> Result<Option<ContextUsageView>, Error> {
        let _one = self.turn.lock().await;
        let parts = &self.parts;
        let model = match target.model {
            TargetModel::Running(model) => Some(model),
            TargetModel::Profile(profile) => timeout(parts.deadline, parts.models.resolve(profile))
                .await
                .map_err(|_elapsed| Error::timeout())??,
        };
        let Some(model) = model else {
            return Ok(None);
        };
        let (reader, setup, request) = self.next_request(target.leaf, &model);
        let measured = measure_next(&reader, &setup, &request)
            .await
            .map_err(|source| session_runtime_err!(Port, "context was not measured", source))?;
        let choice = model.choice;
        Ok(Some(ContextUsageView {
            usage: measured.usage,
            head_seq: target.head_seq,
            leaf: target.leaf,
            root: measured.root,
            profile_id: choice.profile_id,
            model: choice.model,
        }))
    }

    /// Reads the branch that ends with `leaf` for a summary by `model`. Calls no model.
    pub(crate) async fn plan_summary(
        &self,
        leaf: Option<TurnId>,
        model: &ResolvedModel,
        order: SummaryOrder,
    ) -> Result<SummaryPlan, Error> {
        let (reader, setup, request) = self.next_request(leaf, model);
        plan_summary(&reader, setup, &request, order)
            .await
            .map_err(|source| session_runtime_err!(Port, "conversation was not read", source))
    }

    /// What `model` gets after `leaf`: the branch, and the parts that are the same every time.
    fn next_request(
        &self,
        leaf: Option<TurnId>,
        model: &ResolvedModel,
    ) -> (BranchReader, RequestSetup, RequestModel) {
        let parts = &self.parts;
        let choice = &model.choice;
        let setup = RequestSetup::new(
            Some(system_prompt(&parts.folder, &choice.model, &parts.tools)),
            &parts.tools,
            model.provider.capabilities(),
            model.budget,
        );
        let reader = BranchReader {
            db: Arc::clone(&parts.db),
            blobs: Arc::clone(&parts.blobs),
            leaf,
            deadline: parts.deadline,
        };
        let request = RequestModel {
            profile_id: Some(choice.profile_id),
            model: choice.model.clone(),
        };
        (reader, setup, request)
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ContextMeter>();
};
