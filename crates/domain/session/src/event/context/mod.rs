//! Context kinds: roots made and selected.
use crate::prelude::*;

use std::num::NonZeroU32;

use event_records::{self as records, BoundedText, BoundedVec, Content, Usage};
use id_base::{ItemId, TurnId};

use crate::{
    Anchor, ContextRoot, ContextStart, KeptMessage, RootHead, RootPlace, RootSeed, SummaryMethod,
    convert::{
        hold_from_record, hold_to_record, method_from_record, method_to_record, record_error,
    },
    event::empty_ext,
};

/// What the run behind a summary was given and what it cost.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryRun {
    /// How much the writer was given.
    pub method: SummaryMethod,
    /// Model requests made.
    pub requests: u16,
    /// Their usage together.
    pub usage: Usage,
    /// The model that served them.
    pub served_model: Option<BoundedText<128>>,
    /// The upstream provider that served them.
    pub served_provider: Option<BoundedText<64>>,
    /// How long the run took.
    pub latency_ms: u64,
}

/// A text replaced everything up to an anchor for later requests of a branch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextRootCreated {
    /// The root.
    pub root: ContextRoot,
    /// The run that wrote it; present exactly for a summary.
    pub run: Option<SummaryRun>,
}

impl TryFrom<records::ContextRootCreated> for ContextRootCreated {
    type Error = Error;

    fn try_from(body: records::ContextRootCreated) -> Result<Self, Error> {
        let place = place(body.at_turn_id, body.before_round)?;
        let anchor = match body.anchor_round {
            None => Anchor::Turn(body.anchor_turn_id),
            Some(round) => Anchor::Round {
                turn: body.anchor_turn_id,
                round: positive(round, "anchor_round")?,
            },
        };
        let (seed, run) = match body.seed {
            records::ContextSeed::Plan => {
                let plan = body.plan_id.ok_or_else(|| {
                    session_err!(
                        InvalidEvent { field: "plan_id" },
                        "a plan root names no plan"
                    )
                })?;
                (RootSeed::Plan(plan), None)
            }
            records::ContextSeed::Summary(summary) => (
                RootSeed::Summary {
                    summary: summary.summary_id,
                    text: summary.content,
                    carried_plan: body.plan_id,
                },
                Some(SummaryRun {
                    method: method_from_record(summary.method)?,
                    requests: summary.requests,
                    usage: summary.usage,
                    served_model: summary.served_model,
                    served_provider: summary.served_provider,
                    latency_ms: summary.latency_ms,
                }),
            ),
        };
        let kept = body
            .kept_messages
            .into_vec()
            .into_iter()
            .map(|kept| {
                Ok(KeptMessage {
                    message: kept.message_id,
                    kept_bytes: kept
                        .kept_bytes
                        .map(|bytes| positive(bytes, "kept_bytes"))
                        .transpose()?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let event = Self {
            root: ContextRoot {
                head: RootHead {
                    id: body.root_id,
                    previous: body.previous_root_id,
                    place,
                    anchor,
                },
                seed,
                kept: BoundedVec::new(kept).map_err(record_error)?,
            },
            run,
        };
        event.check_summary()?;
        Ok(event)
    }
}

impl TryFrom<ContextRootCreated> for records::ContextRootCreated {
    type Error = Error;

    fn try_from(event: ContextRootCreated) -> Result<Self, Error> {
        event.check_summary()?;
        let ContextRootCreated { root, run } = event;
        let plan_id = root.seed.plan();
        let seed = match (root.seed, run) {
            (RootSeed::Plan(_), None) => records::ContextSeed::Plan,
            (RootSeed::Summary { summary, text, .. }, Some(run)) => {
                records::ContextSeed::Summary(Box::new(records::SummarySeed {
                    summary_id: summary,
                    content: text,
                    method: method_to_record(run.method),
                    requests: run.requests,
                    usage: run.usage,
                    served_model: run.served_model,
                    served_provider: run.served_provider,
                    latency_ms: run.latency_ms,
                }))
            }
            _ => {
                return Err(session_err!(
                    InvalidEvent { field: "seed" },
                    "a summary root and its run go together"
                ));
            }
        };
        let kept = root
            .kept
            .iter()
            .map(|kept| records::KeptMessage {
                message_id: kept.message,
                kept_bytes: kept.kept_bytes.map(NonZeroU32::get),
            })
            .collect();
        Ok(Self {
            root_id: root.head.id,
            previous_root_id: root.head.previous,
            at_turn_id: root.head.place.turn(),
            before_round: root.head.place.before_round().map(NonZeroU32::get),
            anchor_turn_id: root.head.anchor.turn(),
            anchor_round: root.head.anchor.round().map(NonZeroU32::get),
            seed,
            plan_id,
            kept_messages: BoundedVec::new(kept).map_err(record_error)?,
            ext: empty_ext(),
        })
    }
}

impl ContextRootCreated {
    /// A summary has a text and took at least one request.
    fn check_summary(&self) -> Result<(), Error> {
        if let RootSeed::Summary { text, .. } = &self.root.seed {
            let empty = match text {
                Content::Inline(text) => text.is_empty(),
                Content::Blob { blob, .. } => blob.size == 0,
            };
            if empty {
                return Err(session_err!(
                    InvalidEvent { field: "content" },
                    "a summary is empty"
                ));
            }
        }
        if self.run.as_ref().is_some_and(|run| run.requests == 0) {
            return Err(session_err!(
                InvalidEvent { field: "requests" },
                "a summary took no request"
            ));
        }
        Ok(())
    }
}

/// A user chose what follow-ups of a turn start from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextRootSelected {
    /// The active leaf.
    pub turn_id: TurnId,
    /// What its follow-ups start from now.
    pub start: ContextStart,
    /// The `select_context_root` item.
    pub item_id: ItemId,
}

impl TryFrom<records::ContextRootSelected> for ContextRootSelected {
    type Error = Error;

    fn try_from(body: records::ContextRootSelected) -> Result<Self, Error> {
        Ok(Self {
            turn_id: body.turn_id,
            start: ContextStart {
                root: body.root_id,
                hold: hold_from_record(body.hold)?,
            },
            item_id: body.item_id,
        })
    }
}

impl TryFrom<ContextRootSelected> for records::ContextRootSelected {
    type Error = Error;

    fn try_from(event: ContextRootSelected) -> Result<Self, Error> {
        Ok(Self {
            turn_id: event.turn_id,
            root_id: event.start.root,
            hold: hold_to_record(event.start.hold),
            item_id: event.item_id,
            ext: empty_ext(),
        })
    }
}

/// The stored form of a place.
pub(super) fn place(turn: TurnId, before_round: Option<u32>) -> Result<RootPlace, Error> {
    Ok(match before_round {
        None => RootPlace::AfterTurn(turn),
        Some(round) => RootPlace::BeforeRound {
            turn,
            round: positive(round, "before_round")?,
        },
    })
}

fn positive(value: u32, field: &'static str) -> Result<NonZeroU32, Error> {
    NonZeroU32::new(value)
        .ok_or_else(|| session_err!(InvalidEvent { field }, "a count starts at one"))
}
