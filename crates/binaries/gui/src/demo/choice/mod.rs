//! A sample session whose next request waits for the choice of who writes a summary.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{
    ItemId, ProfileId, ServerAddress, SessionId, SummaryChoiceId, TurnId,
};
use client_state::view::{
    Actor, ChoiceEnd, ChoiceEvidence, ChoiceModelView, ChoiceQuestion, ChoiceStanding, ChoiceView,
    ChoiceWork, CostView, EndedChoice, ModelUnusable, Q, SessionStatus, SessionView,
    SummaryChoiceView, SummaryCost, SummaryForecast, SummaryMethod, WriterOutlook,
};

use super::at;
use super::plan::{Stage as PlanStage, planned};

pub(crate) const REQUEST: ItemId = ItemId::from_bytes([81; 16]);

pub(crate) const fn choice_id(n: u8) -> SummaryChoiceId {
    SummaryChoiceId::from_bytes([n; 16])
}

pub(crate) fn question(n: u8, leaf: TurnId) -> ChoiceQuestion {
    let model = |byte, kind: &str, model: &str| ChoiceModelView {
        profile: ProfileId::from_bytes([byte; 16]),
        provider_kind: kind.into(),
        model: model.into(),
    };
    ChoiceQuestion {
        id: choice_id(n),
        item: REQUEST,
        leaf,
        old: model(1, "openrouter", "openai/gpt-6"),
        new: model(2, "openai", "qwen3-32b"),
        conversation_tokens: 210_000,
        limit_tokens: 28_000,
        evidence: ChoiceEvidence::Estimated,
    }
}

/// A finished conversation in which question `n` waits, or ended with `end`.
pub(crate) fn asked(
    session: Q<SessionId>,
    n: u8,
    end: Option<ChoiceEnd>,
) -> Result<SessionView, Error> {
    let mut view = planned(session, PlanStage::Aside, Actor::Master, "")?;
    view.plans = client_state::view::PlansView::default();
    let leaf = view.active_leaf;
    let leaf = leaf.ok_or_else(|| gui_err!(LocalState, "the sample has no turn"))?;
    if end.is_none() {
        view.status = SessionStatus::AwaitingChoice;
        view.choices.waiting = Some(choice_id(n));
    }
    let when = at(-1)?;
    view.choices.all = vec![Arc::new(ChoiceView {
        question: question(n, leaf),
        asked_at: when,
        ended: end.map(|end| EndedChoice { end, at: when }),
    })];
    Ok(view)
}

/// The previous model at a provider, with the most it costs when that is known.
pub(crate) fn hosted(cents: Option<u64>) -> Result<WriterOutlook, Error> {
    let cost = cents.map_or(SummaryCost::Unknown, |cents| {
        SummaryCost::UpTo(CostView::from_pico(cents.saturating_mul(10_000_000_000)))
    });
    ready("https://openrouter.ai", SummaryMethod::Whole, 1, cost)
}

/// The new model on this computer.
pub(crate) fn local() -> Result<WriterOutlook, Error> {
    ready(
        "http://localhost:8080",
        SummaryMethod::Transcript,
        9,
        SummaryCost::NoCharge,
    )
}

pub(crate) const NO_KEY: WriterOutlook = WriterOutlook::Unusable(ModelUnusable::SecretMissing);

fn ready(
    url: &str,
    method: SummaryMethod,
    requests: u16,
    cost: SummaryCost,
) -> Result<WriterOutlook, Error> {
    let server = ServerAddress::of_url(url)
        .map_err(|error| gui_err!(LocalState, "the sample address is malformed", error))?;
    Ok(WriterOutlook::Ready {
        server,
        forecast: SummaryForecast {
            method,
            requests,
            input_tokens: 212_000,
            output_tokens: 4_000,
            cost,
        },
    })
}

/// What the master says about question `n`, for which a request for a summary waits.
pub(crate) fn read(n: u8, old: WriterOutlook, new: WriterOutlook) -> SummaryChoiceView {
    read_for(ChoiceWork::Summary, n, old, new)
}

/// The same for other waiting `work`.
pub(crate) fn read_for(
    work: ChoiceWork,
    n: u8,
    old: WriterOutlook,
    new: WriterOutlook,
) -> SummaryChoiceView {
    SummaryChoiceView {
        question: question(n, TurnId::from_bytes([1; 16])),
        standing: ChoiceStanding::Open { work, old, new },
    }
}
