//! Reads what a request is assembled from. A round and a measurement between turns share it,
//! so both see the same input.
use crate::prelude::*;

use std::collections::BTreeMap;

use agent::{ProviderCaps, ReasoningReplay, ToolComposition, ToolDescriptor};
use session::{
    ContextLimits, ContextView, ThinkingRead, TurnState,
    re_exports::{BlobDigest, ContextRootId, TurnId},
};

use crate::ContextReads;

use super::{
    BlobTexts, ContextBudget, ContextInput, ContextUsage, ParentEnd, RequestModel, Scope,
    SummaryHold, TrimmedView, latest_sample, measure, no_current_turn,
};

mod blobs;

/// What goes into a request besides the conversation.
#[derive(Clone, Debug)]
pub struct RequestSetup {
    pub(crate) system: Option<String>,
    pub(crate) tools: Vec<ToolDescriptor>,
    pub(crate) caps: ProviderCaps,
    pub(crate) budget: ContextBudget,
}

impl RequestSetup {
    /// Offers `tools` in the same way in every mode, or none to a model that cannot call them.
    pub fn new(
        system: Option<String>,
        tools: &ToolComposition,
        caps: ProviderCaps,
        budget: ContextBudget,
    ) -> Self {
        let tools = match caps.tool_calls {
            true => tools.advertised().to_vec(),
            false => Vec::new(),
        };
        Self {
            system,
            tools,
            caps,
            budget,
        }
    }
}

/// How full the window is, and the context root that was measured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MeasuredContext {
    /// The measure.
    pub usage: ContextUsage,
    /// The root the next request starts from; `None` is the start of the conversation.
    pub root: Option<ContextRootId>,
}

/// Measures the next request to `model` on the branch `reads` reads, also between turns.
///
/// Equals [`AssembledContext::usage`](crate::AssembledContext::usage) of that request, as long
/// as nothing is added first.
///
/// # Errors
///
/// [`ErrorKind::Port`] when a read failed, [`ErrorKind::CorruptView`] for an unusable stored
/// value and [`ErrorKind::Agent`] when the current turn alone is over the request bound.
///
/// # Cancellation
///
/// Reads only, so dropping the future changes nothing. `reads` owns the deadlines.
pub async fn measure_next(
    reads: &dyn ContextReads,
    setup: &RequestSetup,
    model: &RequestModel,
) -> Result<MeasuredContext, Error> {
    let loaded = ContextLoader::default()
        .load(reads, setup, Some(model), Scope::Request)
        .await?;
    Ok(MeasuredContext {
        usage: measure(&loaded.input(setup))?,
        root: loaded.view.view.root.as_ref().map(|root| root.id),
    })
}

/// Loads contexts of one branch and remembers what never changes between them.
#[derive(Default)]
pub(crate) struct ContextLoader {
    /// How the parent of each turn ended, read once; `None` leaves it to the context view.
    parents: BTreeMap<TurnId, Option<ParentEnd>>,
    blobs: BTreeMap<BlobDigest, blobs::Cached>,
}

/// Everything one request is assembled from besides its setup.
pub(crate) struct LoadedContext {
    pub(super) view: TrimmedView,
    pub(super) blob_texts: BlobTexts,
    parents: BTreeMap<TurnId, ParentEnd>,
    model: RequestModel,
    hold: SummaryHold,
    /// The setup's budget with what the last reply reported.
    pub(crate) budget: ContextBudget,
}

impl LoadedContext {
    pub(crate) fn input<'a>(&'a self, setup: &'a RequestSetup) -> ContextInput<'a> {
        ContextInput {
            view: &self.view,
            system: setup.system.as_deref(),
            tools: &setup.tools,
            caps: setup.caps,
            budget: self.budget,
            blob_texts: &self.blob_texts,
            parents: &self.parents,
            model: &self.model,
            hold: self.hold,
        }
    }
}

impl ContextLoader {
    /// Reads as much of the branch as `scope` says, for a request to `model`; `None` takes the
    /// model of its last turn.
    pub(crate) async fn load(
        &mut self,
        reads: &dyn ContextReads,
        setup: &RequestSetup,
        model: Option<&RequestModel>,
        scope: Scope,
    ) -> Result<LoadedContext, Error> {
        let limits = ContextLimits {
            max_bytes: match scope {
                Scope::Request => setup.budget.max_bytes(),
                Scope::Everything => u64::MAX,
            },
            thinking: match setup.caps.reasoning_replay {
                ReasoningReplay::Required => ThinkingRead::Keep,
                ReasoningReplay::NotRequired => ThinkingRead::Skip,
            },
        };
        let mut view = TrimmedView::from(reads.read_context(limits).await?);
        let last = view.view.turns.last().map(|turn| &turn.turn);
        let model = match (model, last) {
            (Some(model), _) => model.clone(),
            (None, Some(turn)) => RequestModel::from(turn),
            (None, None) => return Err(no_current_turn()),
        };
        let hold = last.map_or(SummaryHold::None, |turn| turn.exit.into());
        let budget = latest_sample(&view.view, &model)
            .map_or(setup.budget, |sample| setup.budget.with_sample(sample));
        let blob_texts = self
            .blob_texts(
                reads,
                &mut view,
                match scope {
                    Scope::Request => Some(budget.effective_bytes()),
                    Scope::Everything => None,
                },
                setup.caps.replay_format,
            )
            .await?;
        let parents = self.parent_ends(reads, &view.view).await?;
        Ok(LoadedContext {
            view,
            blob_texts,
            parents,
            model,
            hold,
            budget,
        })
    }

    /// How the parents of the view's turns ended, where that can matter to a turn.
    async fn parent_ends(
        &mut self,
        reads: &dyn ContextReads,
        view: &ContextView,
    ) -> Result<BTreeMap<TurnId, ParentEnd>, Error> {
        let mut ends = BTreeMap::new();
        let mut before: Option<TurnState> = None;
        let opened = view.turns.iter().filter(|turn| turn.covered_rounds == 0);
        for turn in opened.map(|turn| &turn.turn) {
            let completed = before.replace(turn.state) == Some(TurnState::Completed);
            if completed || turn.parent_turn_id.is_none() {
                continue;
            }
            let end = match self.parents.get(&turn.turn_id) {
                Some(end) => end.clone(),
                None => {
                    let end = reads.parent_end(turn.turn_id).await?;
                    self.parents.insert(turn.turn_id, end.clone());
                    end
                }
            };
            ends.extend(end.map(|end| (turn.turn_id, end)));
        }
        Ok(ends)
    }
}
