//! What providers reported for earlier requests of the branch.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::{
    ContextView, RoundRecord, RoundUsage, TurnRecord,
    re_exports::{BoundedText, FailureClass, ProfileId, TurnId},
};

use crate::UsageSample;

/// Which model a request goes to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequestModel {
    /// The profile; `None` when the turn has none.
    pub profile_id: Option<ProfileId>,
    /// The model.
    pub model: BoundedText<128>,
}

impl From<&TurnRecord> for RequestModel {
    fn from(turn: &TurnRecord) -> Self {
        Self {
            profile_id: turn.profile_id,
            model: turn.model.clone(),
        }
    }
}

/// A completed request with usable numbers.
#[derive(Clone, Copy)]
pub(super) struct Measured<'a> {
    pub(super) turn: TurnId,
    pub(super) round: u32,
    pub(super) usage: &'a RoundUsage,
}

/// Completed requests the provider reported on, newest first. One that claims more cached
/// than total input is not trusted.
fn measured(view: &ContextView) -> impl Iterator<Item = Measured<'_>> {
    view.turns.iter().rev().flat_map(|turn| {
        turn.rounds
            .iter()
            .rev()
            .map(|round| Measured {
                turn: turn.turn.turn_id,
                round: round.round,
                usage: &round.measured,
            })
            .filter(|call| {
                let usage = call.usage.usage;
                call.usage.context_bytes > 0 && usage.input > 0 && usage.cache_read <= usage.input
            })
    })
}

/// The newest request that started from the view's root and went to `model`.
pub(super) fn latest<'a>(view: &'a ContextView, model: &RequestModel) -> Option<Measured<'a>> {
    let root = view.root.as_ref().map(|root| root.id);
    measured(view).find(|call| {
        call.usage.root == root
            && Some(call.usage.profile_id) == model.profile_id
            && call.usage.model == model.model
    })
}

/// The size of the newest request from the view's root that `model` refused for its size, unless
/// it answered a later one.
pub(crate) fn refused_bytes(view: &ContextView, model: &RequestModel) -> Option<u64> {
    let root = view.root.as_ref().map(|root| root.id);
    let turns = view.turns.iter().rev();
    let mut rounds = turns.flat_map(|turn| turn.rounds.iter().rev());
    let decided = rounds.find(|round| {
        let measured = &round.measured;
        let same = measured.root == root
            && Some(measured.profile_id) == model.profile_id
            && measured.model == model.model;
        same && (round.finish_reason.is_some() || is_refusal(round))
    })?;
    is_refusal(decided).then_some(decided.measured.context_bytes)
}

fn is_refusal(round: &RoundRecord) -> bool {
    round.error_class == Some(FailureClass::ContextTooLarge)
}

/// The newest request of the branch, whatever its root and model.
pub(super) fn latest_of_any(view: &ContextView) -> Option<Measured<'_>> {
    measured(view).next()
}

/// The sample a budget for `model` starts from.
pub(crate) fn latest_sample(view: &ContextView, model: &RequestModel) -> Option<UsageSample> {
    latest(view, model).map(|call| UsageSample {
        context_bytes: call.usage.context_bytes,
        input_tokens: call.usage.usage.input,
    })
}
